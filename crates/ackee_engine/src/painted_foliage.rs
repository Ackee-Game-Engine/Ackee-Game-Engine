//! Painted foliage in a game (Phase 77f): the instances of an entity's `painted_foliage` file,
//! drawn as a terrain's trees are -- instanced, culled by each type's distance, swaying in the
//! wind and crossing to the type's octahedral impostor in the distance (51g, 77a) -- and never
//! spawned as entities.
//!
//! When the entity spawns ([`PendingPaintedFoliage`]) and there is a renderer, the file's types
//! load their `*.foliage.ron` layers into a foliage set on the entity (the terrain's
//! [`TerrainFoliage`] and `FoliageRenderer`, so the wind and the release are theirs too) and
//! the instances go up in patches of [`PATCH_SIZE`] metres a side, one patch per type and
//! square, so the GPU's culling has squares to drop. A world whose origin moves (Phase 55c)
//! puts them up again where the world now is. A run without a renderer draws nothing and
//! changes no report.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_render::{FoliageInstanceDesc, Renderer};
use ackee_scene::foliage_paint::PaintedFoliage;

use crate::game::GameAssets;
use crate::terrain_foliage::TerrainFoliage;

/// Metres along each side of an upload patch.
pub const PATCH_SIZE: f32 = 64.0;

/// A `painted_foliage` section waiting for a renderer: the file it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPaintedFoliage(pub String);

impl Component for PendingPaintedFoliage {}

/// What an entity's painted foliage has put up.
#[derive(Debug, Clone, PartialEq)]
pub struct PaintedFoliageDrawn {
    pub file: String,
    /// Instances drawn, by type.
    pub counts: Vec<usize>,
    /// The patches put up, by key.
    pub patches: Vec<u64>,
    /// The world origin's rebase count they were put up at.
    epoch: u64,
    /// When the file was last written, as it was when they were put up (an editor's brush
    /// writes it).
    modified: Option<std::time::SystemTime>,
}

impl Component for PaintedFoliageDrawn {}

fn patch_key(kind: u16, x: i32, z: i32) -> u64 {
    // Bit 63 keeps painted patches apart from a terrain's own keys on a shared set.
    (1u64 << 63)
        | (u64::from(kind) << 40)
        | ((x as u32 as u64 & 0xf_ffff) << 20)
        | (z as u32 as u64 & 0xf_ffff)
}

/// Loads the painted foliage of entities that are waiting for it, and puts it up again after
/// the world's origin has moved. Runs in `Update` with the renderer in hand.
pub fn update_painted_foliage(world: &mut World) {
    if ackee_render::is_headless(world) {
        // Nothing is drawn; nothing to wait for either.
        let waiting: Vec<Entity> = world
            .query_ref::<(Entity, &PendingPaintedFoliage)>()
            .map(|(e, _)| e)
            .collect();
        for entity in waiting {
            world.remove::<PendingPaintedFoliage>(entity);
        }
        return;
    }
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    let waiting: Vec<(Entity, String)> = world
        .query_ref::<(Entity, &PendingPaintedFoliage)>()
        .map(|(e, p)| (e, p.0.clone()))
        .collect();
    for (entity, file) in waiting {
        world.remove::<PendingPaintedFoliage>(entity);
        if let Err(error) = create(world, entity, &file, &root) {
            ackee_core::log::warn!(%error, %file, "painted foliage could not be drawn");
        }
    }
    let epoch = origin_epoch(world);
    let stale: Vec<(Entity, String)> = world
        .query_ref::<(Entity, &PaintedFoliageDrawn)>()
        .filter(|(_, d)| d.epoch != epoch || d.modified != modified(&root.join(&d.file)))
        .map(|(e, d)| (e, d.file.clone()))
        .collect();
    for (entity, file) in stale {
        if let Err(error) = upload(world, entity, &file, &root) {
            ackee_core::log::warn!(%error, %file, "painted foliage could not be put up again");
        }
    }
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn origin_epoch(world: &World) -> u64 {
    world
        .resource::<ackee_scene::world_origin::WorldOrigin>()
        .map_or(0, |o| o.epoch)
}

fn create(world: &mut World, entity: Entity, file: &str, root: &Path) -> Result<(), String> {
    let painted = PaintedFoliage::load(&root.join(file)).map_err(|e| e.to_string())?;
    let layers = painted
        .types
        .iter()
        .map(|t| {
            ackee_terrain::foliage::FoliageLayer::load(&root.join(&t.foliage))
                .map_err(|error| ackee_core::log::warn!(%error, foliage = %t.foliage, "a painted foliage type's layer did not load"))
                .ok()
        })
        .collect();
    let mut foliage = TerrainFoliage::default();
    foliage.trees = layers;
    crate::terrain_foliage::create_foliage_renderer(
        world,
        entity,
        &mut foliage,
        root,
        |world, mesh| crate::game::foliage_lod(world, root, mesh),
    );
    let _ = world.insert(entity, foliage);
    upload(world, entity, file, root)
}

fn upload(world: &mut World, entity: Entity, file: &str, root: &Path) -> Result<(), String> {
    let painted = PaintedFoliage::load(&root.join(file)).map_err(|e| e.to_string())?;
    let Some(handle) = world
        .get::<ackee_render::FoliageRenderer>(entity)
        .map(|r| r.foliage)
    else {
        return Err("no foliage set was made (no type's layer loaded)".into());
    };
    let layers: Vec<Option<usize>> = world
        .get::<TerrainFoliage>(entity)
        .map(|f| {
            (0..painted.types.len())
                .map(|i| f.render_layer(i))
                .collect()
        })
        .unwrap_or_default();
    let origin = world
        .resource::<ackee_scene::world_origin::WorldOrigin>()
        .copied()
        .filter(|o| o.moved());
    let mut patches: BTreeMap<u64, (usize, Vec<FoliageInstanceDesc>)> = BTreeMap::new();
    let mut counts = vec![0; painted.types.len()];
    for instance in &painted.instances {
        let Some(Some(layer)) = layers.get(usize::from(instance.kind)) else {
            continue;
        };
        let [x, y, z] = instance.position;
        let position = match origin {
            Some(origin) => origin.local([f64::from(x), f64::from(y), f64::from(z)]),
            None => Vec3::new(x, y, z),
        };
        let key = patch_key(
            instance.kind,
            (x / PATCH_SIZE).floor() as i32,
            (z / PATCH_SIZE).floor() as i32,
        );
        patches
            .entry(key)
            .or_insert_with(|| (*layer, Vec::new()))
            .1
            .push(FoliageInstanceDesc {
                position,
                rotation: Quat::from_array(instance.rotation).normalize(),
                scale: instance.scale,
            });
        counts[usize::from(instance.kind)] += 1;
    }
    let old = world
        .get::<PaintedFoliageDrawn>(entity)
        .map(|d| d.patches.clone())
        .unwrap_or_default();
    let renderer = world
        .resource_mut::<Renderer>()
        .ok_or("drawing foliage needs a renderer")?;
    for key in old {
        renderer.remove_foliage_patch(handle, key);
    }
    for (key, (layer, instances)) in &patches {
        renderer.set_foliage_patch(handle, *key, *layer, instances);
    }
    let epoch = origin_epoch(world);
    let _ = world.insert(
        entity,
        PaintedFoliageDrawn {
            file: file.to_owned(),
            counts,
            patches: patches.keys().copied().collect(),
            epoch,
            modified: modified(&root.join(file)),
        },
    );
    Ok(())
}
