//! ABI 1.57: painted trees under gameplay's hand ([ADR 0156](../../../docs/adr/0156-trees-that-fall.md)):
//! whether a ray hit a tree or the ground, felling trees, and which ones started to fall.

use ackee_abi_core::OptOut;
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::*;
use ackee_terrain::felled::Fall;
use ackee_terrain::foliage::place_tree;
use ackee_terrain::{Terrain, TerrainStream, TerrainTrees, TreeId, TreeNear};

use crate::api::HostState;

/// A painted tree of a terrain in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainTree {
    pub terrain: Entity,
    pub id: TreeId,
    /// Its layer in the manifest's `trees`.
    pub layer: usize,
    /// Where it stands, or stood.
    pub base: Vec3,
    pub scale: f32,
    /// The way it falls; `None` while it stands.
    pub falling: Option<Vec3>,
}

/// The standing trees within `reach` metres of a world point on every terrain, nearest first on
/// each.
fn near(world: &World, center: Vec3, reach: f32) -> Vec<(Entity, TreeNear)> {
    if !(center.is_finite() && reach.is_finite() && reach >= 0.0) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (entity, terrain, stream, trees) in
        world.query_ref::<(Entity, &Terrain, &TerrainStream, &TerrainTrees)>()
    {
        let Some(origin) = world_transform(world, entity).map(|t| t.translation) else {
            continue;
        };
        let layout = terrain.layout(stream.0.manifest());
        let trees = trees.near(&layout, &stream.0, origin, center, reach);
        found.extend(trees.into_iter().map(|tree| (entity, tree)));
    }
    found
}

/// The standing tree whose trunk is nearest a world point, at most `reach` metres from it: what
/// a ray that hit a terrain hit, where it was not the ground.
pub fn tree_at(world: &World, point: Vec3, reach: f32) -> Option<TerrainTree> {
    near(world, point, reach)
        .into_iter()
        .min_by(|(_, a), (_, b)| a.distance.total_cmp(&b.distance))
        .map(|(terrain, tree)| TerrainTree {
            terrain,
            id: tree.id,
            layer: tree.layer,
            base: tree.base,
            scale: tree.scale,
            falling: None,
        })
}

/// Fells the trees within `radius` metres of `center`, along `direction`, or away from the
/// centre where that has no horizontal part. A layer with `fell` stands up to a `strength`
/// (kg·m/s) under its momentum; one without falls to any. How many fell; none on a networked
/// client, whose trees are the server's.
pub fn fell_trees(
    world: &mut World,
    center: Vec3,
    radius: f32,
    direction: Vec3,
    strength: f32,
) -> u32 {
    let decides = world
        .resource::<ackee_net::NetRole>()
        .is_none_or(|role| role.has_authority());
    if !decides {
        ackee_core::log::warn!("a networked client fells no trees; the server does");
        return 0;
    }
    if !direction.is_finite() || strength.is_nan() || strength <= 0.0 {
        return 0;
    }
    let along = Vec3::new(direction.x, 0.0, direction.z).try_normalize();
    let mut count = 0;
    for (entity, tree) in near(world, center, radius) {
        let Some(trees) = world.get_mut::<TerrainTrees>(entity) else {
            continue;
        };
        let stands = trees
            .layer(tree.layer)
            .and_then(|layer| layer.fell)
            .is_some_and(|fell| fell.threshold(tree.scale) >= strength);
        let way = along.unwrap_or(tree.base - center);
        if !stands && trees.fell(tree.id, Fall::heading_of(way), false) {
            count += 1;
        }
    }
    count
}

/// The trees that started to fall this frame, on tiles that are loaded.
pub fn trees_felled(world: &World) -> Vec<TerrainTree> {
    let mut out = Vec::new();
    for (entity, terrain, stream, trees) in
        world.query_ref::<(Entity, &Terrain, &TerrainStream, &TerrainTrees)>()
    {
        if trees.started().is_empty() {
            continue;
        }
        let Some(origin) = world_transform(world, entity).map(|t| t.translation) else {
            continue;
        };
        let layout = terrain.layout(stream.0.manifest());
        out.extend(trees.started().iter().filter_map(|&id| {
            let tile = stream.0.tile_data(id.tile.0, id.tile.1)?;
            let layer = usize::from(tile.trees().get(id.index as usize)?.layer);
            let placed = place_tree(&layout, tile, id.tile, id.index, trees.layer(layer)?)?;
            Some(TerrainTree {
                terrain: entity,
                id,
                layer,
                base: origin + placed.position,
                scale: placed.scale,
                falling: Some(trees.fall(id)?.direction()),
            })
        }));
    }
    out
}

pub(crate) fn to_abi(tree: &TerrainTree) -> AckeeTerrainTree {
    let vec = |v: Vec3| AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    };
    AckeeTerrainTree {
        terrain: crate::to_abi_entity(tree.terrain),
        tile_x: tree.id.tile.0,
        tile_z: tree.id.tile.1,
        index: tree.id.index,
        layer: tree.layer as u32,
        position: vec(tree.base),
        scale: tree.scale,
        direction: vec(tree.falling.unwrap_or(Vec3::ZERO)),
    }
}

fn from_abi(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

pub(crate) fn terrain_tree_at(
    _: &mut HostState,
    world: &mut World,
    point: AckeeVec3,
    radius: f32,
    out: OptOut<'_, AckeeTerrainTree>,
) -> bool {
    let Some(tree) = tree_at(world, from_abi(point), radius) else {
        return false;
    };
    out.set(to_abi(&tree));
    true
}

pub(crate) fn terrain_fell_trees(
    _: &mut HostState,
    world: &mut World,
    center: AckeeVec3,
    radius: f32,
    direction: AckeeVec3,
    strength: f32,
) -> u32 {
    fell_trees(
        world,
        from_abi(center),
        radius,
        from_abi(direction),
        strength,
    )
}

pub(crate) fn terrain_tree_felled(
    _: &mut HostState,
    world: &mut World,
    index: u32,
    out: OptOut<'_, AckeeTerrainTree>,
) -> bool {
    let Some(tree) = trees_felled(world).get(index as usize).copied() else {
        return false;
    };
    out.set(to_abi(&tree));
    true
}
