//! Runtime terraforming at the end of the frame (ABI 1.55, ADR 0155): the terrain tiles
//! gameplay changed this frame, gathered in [`TerrainEdits`], go to the GPU (the rectangle
//! that changed in each), lose their colliders (which `update_terrain_colliders` builds again
//! from the new heights at the next fixed step, before physics runs) and have their grass and
//! trees grown again.
//!
//! The tiles themselves changed when gameplay asked (`ackee_terrain::edit`), so height
//! queries answered with the new ground straight away; this only catches the rest up, once a
//! frame however many edits there were.

use ackee_ecs::{Entity, World};
use ackee_physics::Physics;
use ackee_render::{Renderer, TerrainRenderer};
use ackee_script_host::{Overlays, Tunnels};
use ackee_terrain::edit::{TerrainEdits, TerrainXray};

use crate::terrain_streaming::TerrainStream;

/// Gives drawing, physics and foliage the tiles gameplay changed this frame.
pub fn apply_terrain_edits(world: &mut World) {
    let Some(edits) = world.resource_mut::<TerrainEdits>() else {
        return;
    };
    if edits.is_empty() {
        return;
    }
    ackee_core::profile_scope!("terrain edits");
    let changed = edits.take();
    if !ackee_render::is_headless(world) && world.resource::<Renderer>().is_some() {
        world.resource_scope::<Renderer, _>(|world, renderer| {
            for &(entity, (x, z), rect) in &changed {
                let (Some(gpu), Some(stream)) = (
                    world.get::<TerrainRenderer>(entity),
                    world.get::<TerrainStream>(entity),
                ) else {
                    continue;
                };
                // A tile not on the GPU yet is uploaded whole, from the changed data, when it
                // streams in.
                if let Some(tile) = stream.0.tile_data(x, z) {
                    renderer.update_terrain_tile_region(gpu.terrain, x, z, tile, rect);
                }
            }
        });
    }
    if let Some(physics) = world.resource_mut::<Physics>() {
        for &(entity, tile, _) in &changed {
            physics.remove_terrain_tile(entity, tile);
        }
    }
    let mut by_terrain: Vec<(Entity, Vec<(u32, u32)>)> = Vec::new();
    for &(entity, tile, _) in &changed {
        match by_terrain.iter_mut().find(|(e, _)| *e == entity) {
            Some((_, tiles)) => tiles.push(tile),
            None => by_terrain.push((entity, vec![tile])),
        }
    }
    for (entity, tiles) in by_terrain {
        // Water poured on it follows it (ABI 1.61).
        let here: Vec<_> = changed
            .iter()
            .filter(|(terrain, ..)| *terrain == entity)
            .map(|&(_, tile, rect)| (tile, rect))
            .collect();
        ackee_script_host::water_ground_changed(world, entity, &here);
        // And the navigation, where it follows the ground (ADR 0162).
        crate::nav_follow::ground_changed(world, entity, here.iter().copied());
        crate::terrain_foliage::regrow_tiles(world, entity, &tiles);
    }
}

/// Gives the renderer the insides of the world's tunnels, which the sky does not light, and how
/// far the camera sees through the ground (ABI 1.60, ADR 0160). Every frame, whatever the world:
/// one without either, such as the editor's after Play, puts both back.
pub fn feed_underground(world: &mut World) {
    let xray = world.resource::<TerrainXray>().copied().unwrap_or_default();
    let shelters: Vec<ackee_render::Shelter> =
        world
            .resource::<Tunnels>()
            .map_or_else(Vec::new, |tunnels| {
                tunnels
                    .shelters(world)
                    .map(|s| ackee_render::Shelter {
                        a: s.a,
                        b: s.b,
                        radius: s.radius,
                        sky_a: s.sky_a,
                        sky_b: s.sky_b,
                    })
                    .collect()
            });
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_terrain_xray(xray.0);
        renderer.set_shelters(shelters);
    }
    feed_overlay(world);
}

/// Gives the renderer the data overlay gameplay shows (ABI 1.62, ADR 0162), or none.
fn feed_overlay(world: &mut World) {
    let origin = world
        .resource::<crate::world_origin::WorldOrigin>()
        .map_or([0.0; 3], |origin| origin.offset);
    let overlay = world.resource::<Overlays>().and_then(|all| {
        let (overlay, opacity) = all.shown()?;
        Some(ackee_render::WorldOverlay {
            columns: overlay.columns,
            rows: overlay.rows,
            origin: [
                (overlay.origin[0] - origin[0]) as f32,
                (overlay.origin[1] - origin[2]) as f32,
            ],
            cell: overlay.cell,
            smooth: overlay.smooth,
            heights: (overlay.top > overlay.bottom).then_some((
                (overlay.bottom - origin[1]) as f32,
                (overlay.top - origin[1]) as f32,
            )),
            opacity,
            values: overlay.values.clone(),
            colors: overlay.colors.clone(),
        })
    });
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_world_overlay(overlay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::Vec3;
    use ackee_scene::Transform;
    use ackee_terrain::edit::{Clearing, Sculpt, SculptTool};
    use ackee_terrain::{
        StreamingRequest, StreamingSettings, StreamingSource, Terrain, TerrainLayer,
        TerrainManifest, TerrainStreamer, TileData,
    };

    /// A flat 2 × 2 terrain, 1024 m across and 100 tall, its entity 10 m up, every tile loaded
    /// from memory, and a streaming source over its middle.
    fn world_with_terrain() -> (World, Entity) {
        let manifest = TerrainManifest::new((2, 2), vec![TerrainLayer::new("ground")]);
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
        world.insert_resource(Physics::default());
        let entity = world.spawn_bundle((
            Transform::from_translation(Vec3::new(0.0, 10.0, 0.0)),
            terrain,
            TerrainStream(stream),
        ));
        world.spawn_bundle((
            Transform::from_translation(Vec3::new(40.0, 50.0, 40.0)),
            StreamingSource {
                collider_radius: 64.0,
            },
        ));
        (world, entity)
    }

    fn ground_under(world: &mut World, x: f32, z: f32) -> f32 {
        crate::terrain_physics::update_terrain_colliders(world);
        world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
        world
            .resource::<Physics>()
            .unwrap()
            .raycast(Vec3::new(x, 200.0, z), Vec3::NEG_Y, 400.0, None)
            .expect("ground under the point")
            .point
            .y
    }

    #[test]
    fn colliders_take_the_new_ground_after_the_frame() {
        let (mut world, entity) = world_with_terrain();
        assert!((ground_under(&mut world, 40.0, 40.0) - 10.0).abs() < 0.01);

        let changed = {
            let stream = world.get_mut::<TerrainStream>(entity).unwrap();
            ackee_terrain::edit::sculpt(
                &mut stream.0,
                &Sculpt {
                    tool: SculptTool::Flatten,
                    center: (40.0, 40.0),
                    radius: 20.0,
                    hardness: 0.8,
                    amount: 1.0,
                    target: 30.0,
                    noise_size: 1.0,
                    seed: 0,
                    clear: Clearing::default(),
                },
            )
        };
        let mut edits = TerrainEdits::default();
        edits.note(entity, &changed);
        world.insert_resource(edits);
        apply_terrain_edits(&mut world);
        assert!(world.resource::<TerrainEdits>().unwrap().is_empty());
        assert!((ground_under(&mut world, 40.0, 40.0) - 40.0).abs() < 0.05);
    }
}
