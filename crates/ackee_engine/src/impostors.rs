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
//!
//! **Through the tool jobs (Phase 57f).** With an [`ImpostorBaking`] resource, a model's
//! impostor is baked by `ackee_bake::impostor` -- rays on the CPU, the reference, or on the
//! GPU's tool jobs, held to it -- from the model file ([`ImpostorModel`]) and handed to the
//! renderer as an atlas ([`bake_model_on`]). Without one, the renderer draws the bake as it
//! always has, and the two agree to within a texel along the silhouette
//! (`ackee_render`'s `a_job_baked_atlas_is_the_drawn_one`). An entity with levels of detail
//! is baked from its last level, which only the renderer has, so it is the renderer's.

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

/// The model file an entity with an `impostor` section draws, for a bake through the tool
/// jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpostorModel(pub std::path::PathBuf);

impl Component for ImpostorModel {}

/// Bake impostors through the tool jobs (Phase 57f) rather than the renderer's own pass: on
/// `device` (`auto` keeps the CPU, the reference; `gpu` traces on the GPU's tool jobs), with
/// `verify` holding the GPU's atlas to the CPU's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImpostorBaking {
    pub device: ackee_gpu_jobs::ToolDevice,
    pub verify: bool,
}

/// A model's impostor baked through the tool jobs from its file (its primitives placed and
/// its materials' base colour, base colour texture and cutoff) and given to the renderer as an
/// atlas, its mips made with the next frame.
pub fn bake_model_on(
    world: &mut World,
    model: &std::path::Path,
    settings: ImpostorSettings,
    device: ackee_gpu_jobs::ToolDevice,
    verify: bool,
) -> Result<Handle<GpuImpostor>, String> {
    let source = crate::game::with_model_images(
        world,
        model,
        ackee_bake::impostor::ImpostorSource::from_model,
    )
    .ok_or_else(|| format!("cannot read `{}`", model.display()))?;
    let layout = ackee_bake::impostor::ImpostorLayout {
        frames: settings.frames,
        resolution: settings.resolution,
        hemisphere: settings.hemisphere,
    };
    let (atlas, _) = ackee_bake::impostor::bake_impostor_on(&source, layout, device, verify)?;
    let renderer = world
        .resource_mut::<Renderer>()
        .ok_or("baking an impostor needs a renderer")?;
    renderer
        .impostor_from_atlas(
            settings,
            (atlas.center, atlas.radius),
            &atlas.albedo,
            &atlas.normal_depth,
        )
        .map_err(|e| e.to_string())
}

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
    let mut pending: Vec<(Entity, ImpostorDesc, Vec<_>, Option<std::path::PathBuf>)> = world
        .query_ref::<(
            Entity,
            &PendingImpostor,
            &MeshRenderer,
            Option<&MeshParts>,
            Option<&MeshLods>,
            Option<&ImpostorModel>,
        )>()
        .map(|(entity, pending, renderer, parts, lods, model)| {
            // Levels of detail are the renderer's: the model file is only the first.
            let model = model
                .filter(|_| lods.is_none_or(|lods| lods.levels.len() <= 1))
                .map(|model| model.0.clone());
            (entity, pending.0, parts_of(renderer, parts, lods), model)
        })
        .collect();
    let jobs = world.resource::<ImpostorBaking>().copied();
    if pending.is_empty() {
        return;
    }
    pending.sort_by_key(|(entity, ..)| entity.to_bits());
    let mut library = world
        .remove_resource::<ImpostorLibrary>()
        .unwrap_or_default();
    for (entity, desc, parts, model) in pending {
        world.remove::<PendingImpostor>(entity);
        let settings = ImpostorSettings {
            frames: desc.frames.clamp(2, 32),
            resolution: desc.resolution.clamp(8, 512),
            hemisphere: desc.hemisphere,
            roughness: 0.85,
            occlusion: 0.0,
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
                let settings = ImpostorSettings {
                    roughness,
                    ..settings
                };
                // Through the tool jobs where asked for and the model file is known; the
                // renderer's own pass otherwise, or where the job cannot run.
                let baked = match (jobs, &model) {
                    (Some(jobs), Some(model)) => {
                        match bake_model_on(world, model, settings, jobs.device, jobs.verify) {
                            Ok(handle) => Some(handle),
                            Err(error) => {
                                ackee_core::log::warn!(
                                    %error,
                                    "an impostor is drawn by the renderer instead"
                                );
                                None
                            }
                        }
                    }
                    _ => None,
                };
                let Some(renderer) = world.resource_mut::<Renderer>() else {
                    break;
                };
                let handle = match baked {
                    Some(handle) => handle,
                    None => renderer.bake_impostor(&parts, settings),
                };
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
