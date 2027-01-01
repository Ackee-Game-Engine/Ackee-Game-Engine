//! ABI 1.55 engine functions (ADR 0155): runtime terraforming. Gameplay sculpts the ground,
//! levels it along a path and paints its layers while the game runs.
//!
//! An edit changes every terrain (an entity with a `Terrain` and a `TerrainStream`) whose
//! ground it reaches, in [`ackee_terrain::edit`]: its tiles at once, so the height queries of
//! ABI 1.8 answer with the new ground in the same frame. What changed is noted in the
//! [`TerrainEdits`] resource, from which the engine updates drawing, colliders and foliage at
//! the end of the frame.

use crate::api::HostState;
use crate::api_ground::WorldBounds;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::*;
use ackee_terrain::edit::{
    self, Changed, Clearing, Paint, PathFlatten, Sculpt, SculptTool, TerrainEdits,
};
use ackee_terrain::{Terrain, TerrainStream, TerrainStreamer};

/// The most points [`terrain_flatten_path`] takes.
pub const MAX_PATH_POINTS: usize = 4096;

pub(crate) fn clearing(flags: u32) -> Clearing {
    Clearing {
        trees: flags & ACKEE_TERRAIN_CLEAR_TREES != 0,
        grass: flags & ACKEE_TERRAIN_CLEAR_GRASS != 0,
    }
}

/// Notes what an edit of terrain `entity` changed, for the engine to catch up with.
pub(crate) fn note(world: &mut World, entity: Entity, changed: &Changed) {
    if changed.is_empty() {
        return;
    }
    if world.resource::<TerrainEdits>().is_none() {
        world.insert_resource(TerrainEdits::default());
    }
    if let Some(edits) = world.resource_mut::<TerrainEdits>() {
        edits.note(entity, changed);
    }
}

/// Runs `edit` on every streamed terrain, given the terrain's entity position, and notes what
/// it changed. Whether anything did.
pub(crate) fn edit_terrains(
    world: &mut World,
    mut edit: impl FnMut(&mut TerrainStreamer, Vec3) -> Changed,
) -> bool {
    let terrains: Vec<(Entity, Vec3)> = world
        .query_ref::<(Entity, &Terrain, &TerrainStream)>()
        .map(|(entity, _, _)| entity)
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|entity| Some((entity, world_transform(world, entity)?.translation)))
        .collect();
    let bounds = world
        .resource::<WorldBounds>()
        .map(|bounds| bounds.corners(world));
    let mut any = false;
    for (entity, origin) in terrains {
        let Some(stream) = world.get_mut::<TerrainStream>(entity) else {
            continue;
        };
        // Only what gameplay asks for stays within the world's bounds: the engine's own upkeep,
        // such as filling a tunnel that goes, does not.
        let (x, z) = (f64::from(origin.x), f64::from(origin.z));
        stream
            .0
            .set_edit_area(bounds.map(|(lo, hi)| ((lo.0 - x, lo.1 - z), (hi.0 - x, hi.1 - z))));
        let changed = edit(&mut stream.0, origin);
        stream.0.set_edit_area(None);
        if changed.is_empty() {
            continue;
        }
        any = true;
        note(world, entity, &changed);
    }
    any
}

pub(crate) fn terrain_sculpt(
    _: &mut HostState,
    world: &mut World,
    desc: AckeeTerrainSculpt,
) -> bool {
    let tool = match desc.tool {
        ACKEE_SCULPT_RAISE => SculptTool::Raise,
        ACKEE_SCULPT_LOWER => SculptTool::Lower,
        ACKEE_SCULPT_SMOOTH => SculptTool::Smooth,
        ACKEE_SCULPT_FLATTEN => SculptTool::Flatten,
        ACKEE_SCULPT_NOISE => SculptTool::Noise,
        _ => return false,
    };
    let numbers = [
        desc.center.x,
        desc.center.z,
        desc.radius,
        desc.hardness,
        desc.amount,
        desc.target_height,
        desc.noise_size,
    ];
    if numbers.iter().any(|n| !n.is_finite()) || desc.radius <= 0.0 {
        return false;
    }
    edit_terrains(world, |stream, origin| {
        let center = ackee_terrain::local_xz(desc.center.x, desc.center.z, origin);
        edit::sculpt(
            stream,
            &Sculpt {
                tool,
                center,
                radius: desc.radius,
                hardness: desc.hardness,
                amount: desc.amount,
                target: desc.target_height - origin.y,
                noise_size: desc.noise_size,
                seed: desc.seed,
                clear: clearing(desc.flags),
            },
        )
    })
}

pub(crate) fn terrain_flatten_path(
    _: &mut HostState,
    world: &mut World,
    points: &[AckeeVec3],
    width: f32,
    falloff: f32,
    flags: u32,
) -> bool {
    if points.is_empty()
        || points.len() > MAX_PATH_POINTS
        || !width.is_finite()
        || !falloff.is_finite()
        || width < 0.0
        || falloff < 0.0
        || points
            .iter()
            .any(|p| !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()))
    {
        return false;
    }
    edit_terrains(world, |stream, origin| {
        let local = points
            .iter()
            .map(|p| {
                let (x, z) = ackee_terrain::local_xz(p.x, p.z, origin);
                Vec3::new(x as f32, p.y - origin.y, z as f32)
            })
            .collect();
        edit::flatten_path(
            stream,
            &PathFlatten {
                points: local,
                width,
                falloff,
                clear: clearing(flags),
            },
        )
    })
}

pub(crate) fn terrain_paint(
    _: &mut HostState,
    world: &mut World,
    layer: &str,
    center: AckeeVec3,
    radius: f32,
    hardness: f32,
    amount: f32,
) -> bool {
    if [center.x, center.z, radius, hardness, amount]
        .iter()
        .any(|n| !n.is_finite())
        || radius <= 0.0
    {
        return false;
    }
    edit_terrains(world, |stream, origin| {
        let Some(index) = stream
            .manifest()
            .layers
            .iter()
            .position(|l| l.name == layer)
        else {
            return Vec::new();
        };
        edit::paint(
            stream,
            &Paint {
                layer: index,
                center: ackee_terrain::local_xz(center.x, center.z, origin),
                radius,
                hardness,
                amount,
            },
        )
    })
}

fn holes(world: &mut World, center: AckeeVec3, radius: f32, hole: bool) -> bool {
    if [center.x, center.z, radius].iter().any(|n| !n.is_finite()) || radius <= 0.0 {
        return false;
    }
    edit_terrains(world, |stream, origin| {
        let center = ackee_terrain::local_xz(center.x, center.z, origin);
        edit::set_holes(stream, center, radius, hole)
    })
}

pub(crate) fn terrain_cut_holes(
    _: &mut HostState,
    world: &mut World,
    center: AckeeVec3,
    radius: f32,
) -> bool {
    holes(world, center, radius, true)
}

pub(crate) fn terrain_fill_holes(
    _: &mut HostState,
    world: &mut World,
    center: AckeeVec3,
    radius: f32,
) -> bool {
    holes(world, center, radius, false)
}

pub(crate) fn terrain_set_xray(_: &mut HostState, world: &mut World, amount: f32) -> bool {
    if !amount.is_finite() {
        return false;
    }
    world.insert_resource(edit::TerrainXray(amount.clamp(0.0, 1.0)));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_terrain::terrain_sample;
    use ackee_scene::Transform;
    use ackee_terrain::{
        StreamingRequest, StreamingSettings, TerrainLayer, TerrainManifest, TileData,
    };

    /// A world with one 2 × 2 terrain, 1024 metres across and 100 tall, flat at its entity's
    /// height of 10 m, every tile loaded from memory.
    fn world_with_terrain() -> (World, Entity) {
        let manifest = TerrainManifest::new(
            (2, 2),
            vec![TerrainLayer::new("grass"), TerrainLayer::new("dirt")],
        );
        let terrain = Terrain {
            asset: "/nowhere/test.terrain.ron".into(),
            world_size: 1024.0,
            height_scale: 100.0,
            layer: "terrain".into(),
            friction: 0.8,
            layer_friction: Vec::new(),
            load_radius: 2000.0,
            tile_budget: 16,
        };
        let mut stream = TerrainStreamer::new(
            &terrain.asset,
            manifest.clone(),
            terrain.layout(&manifest),
            StreamingSettings::default(),
        );
        for z in 0..2 {
            for x in 0..2 {
                stream.set_tile_override(x, z, std::sync::Arc::new(TileData::flat(0)));
            }
        }
        stream.update(&[StreamingRequest {
            position: Vec3::ZERO,
            reach: 2000.0,
            required: 2000.0,
        }]);
        let mut world = World::new();
        let entity = world.spawn_bundle((
            Transform::from_translation(Vec3::new(0.0, 10.0, 0.0)),
            terrain,
            TerrainStream(stream),
        ));
        (world, entity)
    }

    fn height(world: &World, x: f32, z: f32) -> f32 {
        terrain_sample(world, x, z).expect("ground there").height
    }

    #[test]
    fn a_flatten_takes_the_world_height_and_is_read_back_at_once() {
        let (mut world, entity) = world_with_terrain();
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let desc = AckeeTerrainSculpt {
            struct_size: size_of::<AckeeTerrainSculpt>() as u32,
            tool: ACKEE_SCULPT_FLATTEN,
            center: AckeeVec3 {
                x: 100.0,
                y: 0.0,
                z: -50.0,
            },
            radius: 30.0,
            hardness: 0.5,
            amount: 1.0,
            target_height: 35.0,
            ..Default::default()
        };
        assert!(terrain_sculpt(&mut state, &mut world, desc));
        assert!((height(&world, 100.0, -50.0) - 35.0).abs() < 0.01);
        assert!(
            (height(&world, 200.0, -50.0) - 10.0).abs() < 0.01,
            "outside the circle"
        );
        let edits = world.resource_mut::<TerrainEdits>().expect("noted");
        let changed = edits.take();
        assert!(!changed.is_empty());
        assert!(changed.iter().all(|(e, _, _)| *e == entity));
        // Off the terrain, and an unknown tool: nothing.
        let off = AckeeTerrainSculpt {
            center: AckeeVec3 {
                x: 5000.0,
                y: 0.0,
                z: 0.0,
            },
            ..desc
        };
        assert!(!terrain_sculpt(&mut state, &mut world, off));
        assert!(!terrain_sculpt(
            &mut state,
            &mut world,
            AckeeTerrainSculpt { tool: 99, ..desc }
        ));
    }

    #[test]
    fn a_path_levels_a_road_bed_in_world_heights() {
        let (mut world, _) = world_with_terrain();
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let points = [
            AckeeVec3 {
                x: -100.0,
                y: 20.0,
                z: 0.0,
            },
            AckeeVec3 {
                x: 100.0,
                y: 40.0,
                z: 0.0,
            },
        ];
        assert!(terrain_flatten_path(
            &mut state, &mut world, &points, 10.0, 6.0, 0
        ));
        assert!((height(&world, 0.0, 0.0) - 30.0).abs() < 0.01);
        assert!(
            (height(&world, 0.0, 40.0) - 10.0).abs() < 0.01,
            "past the falloff"
        );
        assert!(!terrain_flatten_path(
            &mut state,
            &mut world,
            &[],
            10.0,
            6.0,
            0
        ));
        assert!(!terrain_flatten_path(
            &mut state, &mut world, &points, -1.0, 6.0, 0
        ));
    }

    #[test]
    fn a_hole_is_told_from_the_edge_of_the_map() {
        let (mut world, _) = world_with_terrain();
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let at = AckeeVec3 {
            x: 40.0,
            y: 0.0,
            z: 40.0,
        };
        let is_hole = crate::api_terrain::terrain_is_hole_at;
        assert!(!is_hole(&mut state, &mut world, 40.0, 40.0));
        assert!(terrain_cut_holes(&mut state, &mut world, at, 6.0));
        assert!(terrain_sample(&world, 40.0, 40.0).is_none());
        assert!(is_hole(&mut state, &mut world, 40.0, 40.0));
        assert!(terrain_sample(&world, 9000.0, 0.0).is_none());
        assert!(!is_hole(&mut state, &mut world, 9000.0, 0.0));
        assert!(!world.resource::<TerrainEdits>().unwrap().is_empty());
        assert!(terrain_fill_holes(&mut state, &mut world, at, 6.0));
        assert!((height(&world, 40.0, 40.0) - 10.0).abs() < 0.01);
        assert!(!terrain_cut_holes(&mut state, &mut world, at, 0.0));
        assert!(!terrain_cut_holes(&mut state, &mut world, at, f32::NAN));
    }

    #[test]
    fn painting_needs_a_layer_the_terrain_has() {
        let (mut world, _) = world_with_terrain();
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let at = AckeeVec3 {
            x: 10.0,
            y: 0.0,
            z: 10.0,
        };
        assert!(!terrain_paint(
            &mut state, &mut world, "sand", at, 8.0, 0.5, 1.0
        ));
        assert!(terrain_paint(
            &mut state, &mut world, "dirt", at, 8.0, 0.5, 1.0
        ));
        assert_eq!(
            terrain_sample(&world, 10.0, 10.0).unwrap().layer_name,
            "dirt"
        );
    }
}
