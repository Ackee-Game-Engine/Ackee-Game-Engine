//! ABI 1.62 engine functions (ADR 0162): ground to build on, heightmaps laid on a running
//! terrain, and the part of the world gameplay may change.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_abi_core::OptOut;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::*;
use ackee_terragen::heightmap::Heightmap;
use ackee_terrain::edit::{self, Plot};
use ackee_terrain::{Terrain, TerrainLayout, TerrainQuery, TerrainStream, TileData, TileSource};

use crate::api::HostState;
use crate::api_terraform::{clearing, edit_terrains};
use crate::{from_abi_entity, to_abi_entity};

/// The part of the world gameplay may change, as absolute X and Z (a resource; without one, all
/// of it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldBounds {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

fn origin(world: &World) -> [f64; 3] {
    world
        .resource::<WorldOrigin>()
        .map_or([0.0; 3], |origin| origin.offset)
}

impl WorldBounds {
    /// Its corners in the world as it is now.
    pub(crate) fn corners(&self, world: &World) -> ((f64, f64), (f64, f64)) {
        let [x, _, z] = origin(world);
        (
            (self.min[0] - x, self.min[1] - z),
            (self.max[0] - x, self.max[1] - z),
        )
    }
}

/// Whether gameplay may change the world at a point.
pub(crate) fn may_edit(world: &World, x: f32, z: f32) -> bool {
    world.resource::<WorldBounds>().is_none_or(|bounds| {
        let (lo, hi) = bounds.corners(world);
        let (x, z) = (f64::from(x), f64::from(z));
        x >= lo.0 && z >= lo.1 && x <= hi.0 && z <= hi.1
    })
}

pub(crate) fn world_set_bounds(
    _: &mut HostState,
    world: &mut World,
    min: AckeeVec3,
    max: AckeeVec3,
) -> bool {
    if [min.x, min.z, max.x, max.z].iter().any(|v| !v.is_finite()) {
        return false;
    }
    if max.x <= min.x || max.z <= min.z {
        world.remove_resource::<WorldBounds>();
        return true;
    }
    let [x, _, z] = origin(world);
    world.insert_resource(WorldBounds {
        min: [f64::from(min.x) + x, f64::from(min.z) + z],
        max: [f64::from(max.x) + x, f64::from(max.z) + z],
    });
    true
}

pub(crate) fn world_bounds(
    _: &mut HostState,
    world: &mut World,
    min: OptOut<'_, AckeeVec3>,
    max: OptOut<'_, AckeeVec3>,
) -> bool {
    let Some(bounds) = world.resource::<WorldBounds>() else {
        return false;
    };
    let (lo, hi) = bounds.corners(world);
    let corner = |(x, z): (f64, f64)| AckeeVec3 {
        x: x as f32,
        y: 0.0,
        z: z as f32,
    };
    min.set(corner(lo));
    max.set(corner(hi));
    true
}

/// A terrain's tiles over some ground, loaded or not.
struct Tiles {
    tiles: (u32, u32),
    held: HashMap<(u32, u32), Arc<TileData>>,
}

impl TileSource for Tiles {
    fn tiles(&self) -> (u32, u32) {
        self.tiles
    }

    fn tile(&self, x: u32, z: u32) -> Option<&TileData> {
        self.held.get(&(x, z)).map(Arc::as_ref)
    }
}

/// The ground between two corners of the world, wherever the camera is: what is built on ground
/// must not depend on which of it has streamed in.
pub(crate) struct Ground {
    terrains: Vec<(Vec3, TerrainLayout, Tiles)>,
}

impl Ground {
    pub(crate) fn between(world: &World, lo: Vec3, hi: Vec3) -> Self {
        let terrains = world
            .query_ref::<(Entity, &Terrain, &TerrainStream)>()
            .filter_map(|(entity, terrain, stream)| {
                let origin = world_transform(world, entity)?.translation;
                let layout = terrain.layout(stream.0.manifest());
                let [width, depth] = layout.extent().map(f64::from);
                let size = f64::from(layout.tile_size());
                let tile = |x: f32, z: f32| {
                    let (x, z) = ackee_terrain::local_xz(x, z, origin);
                    (
                        ((x + width / 2.0) / size).floor() as i64,
                        ((z + depth / 2.0) / size).floor() as i64,
                    )
                };
                let (a, b) = (tile(lo.x, lo.z), tile(hi.x, hi.z));
                let last = (i64::from(layout.tiles.0) - 1, i64::from(layout.tiles.1) - 1);
                let mut held = HashMap::new();
                for z in a.1.max(0)..=b.1.min(last.1) {
                    for x in a.0.max(0)..=b.0.min(last.0) {
                        let at = (x as u32, z as u32);
                        if let Some(data) = stream.0.tile_wherever(at.0, at.1) {
                            held.insert(at, data);
                        }
                    }
                }
                let tiles = Tiles {
                    tiles: layout.tiles,
                    held,
                };
                Some((origin, layout, tiles))
            })
            .collect();
        Self { terrains }
    }

    /// The highest ground under a point, and its normal.
    pub(crate) fn at(&self, x: f32, z: f32) -> Option<(f32, Vec3)> {
        self.terrains
            .iter()
            .filter_map(|(origin, layout, tiles)| {
                let (lx, lz) = ackee_terrain::local_xz(x, z, *origin);
                let (height, normal) =
                    TerrainQuery::new(*layout, tiles).height_and_normal_at_local(lx, lz)?;
                Some((origin.y + height, normal))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    pub(crate) fn height(&self, x: f32, z: f32) -> Option<f32> {
        self.at(x, z).map(|(height, _)| height)
    }

    fn is_hole(&self, x: f32, z: f32) -> bool {
        self.terrains.iter().any(|(origin, layout, tiles)| {
            let (lx, lz) = ackee_terrain::local_xz(x, z, *origin);
            TerrainQuery::new(*layout, tiles).is_hole_at_local(lx, lz)
        })
    }

    /// The finest cell of any terrain here.
    fn cell(&self) -> f32 {
        (self.terrains.iter())
            .map(|(_, layout, _)| layout.cell_size())
            .fold(2.0, f32::min)
    }
}

/// The most places looked at along each side of an area.
const LOOKS: f32 = 64.0;

fn plot_of(area: &AckeeGroundArea, origin: Vec3) -> Plot {
    Plot {
        center: ackee_terrain::local_xz(area.center.x, area.center.z, origin),
        size: (area.size.x, area.size.y),
        yaw: area.yaw,
        falloff: 0.0,
        clear: edit::Clearing::default(),
    }
}

fn sound(area: &AckeeGroundArea) -> bool {
    [
        area.center.x,
        area.center.z,
        area.yaw,
        area.size.x,
        area.size.y,
        area.max_slope,
        area.clearance,
    ]
    .iter()
    .all(|v| v.is_finite())
        && area.size.x > 0.0
        && area.size.y > 0.0
}

pub(crate) fn terrain_buildable(
    _: &mut HostState,
    world: &mut World,
    area: AckeeGroundArea,
    out: OptOut<'_, AckeeGroundReport>,
) -> bool {
    if !sound(&area) {
        return false;
    }
    let report = survey(world, &area);
    out.set(report);
    report.flags == 0
}

pub(crate) fn survey(world: &World, area: &AckeeGroundArea) -> AckeeGroundReport {
    let plot = plot_of(area, Vec3::ZERO);
    let (hx, hz) = (area.size.x * 0.5, area.size.y * 0.5);
    let reach = libm::sqrtf(hx * hx + hz * hz);
    let middle = Vec3::new(area.center.x, 0.0, area.center.z);
    let spread = Vec3::new(reach, 0.0, reach);
    let ground = Ground::between(world, middle - spread, middle + spread);
    let steps = |size: f32| (size / ground.cell()).ceil().clamp(1.0, LOOKS) as u32;
    let (nx, nz) = (steps(area.size.x), steps(area.size.y));
    let water = world.resource::<Physics>();
    let mut flags = 0;
    let (mut lowest, mut highest) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut sum, mut count, mut steepest) = (0.0f64, 0u32, 1.0f32);
    for j in 0..=nz {
        for i in 0..=nx {
            let (u, v) = (i as f32 / nx as f32, j as f32 / nz as f32);
            let (x, z) = plot.place((u * 2.0 - 1.0) * hx, (v * 2.0 - 1.0) * hz);
            let (x, z) = (x as f32, z as f32);
            if !may_edit(world, x, z) {
                flags |= ACKEE_GROUND_OUT_OF_BOUNDS;
            }
            let Some((height, normal)) = ground.at(x, z) else {
                flags |= match ground.is_hole(x, z) {
                    true => ACKEE_GROUND_HOLE,
                    false => ACKEE_GROUND_OFF_TERRAIN,
                };
                continue;
            };
            lowest = lowest.min(height);
            highest = highest.max(height);
            sum += f64::from(height);
            count += 1;
            steepest = steepest.min(normal.y);
            let wet = water.and_then(|p| p.water_query(x, z));
            if wet.is_some_and(|w| w.height > height) {
                flags |= ACKEE_GROUND_UNDER_WATER;
            }
        }
    }
    let slope = libm::acosf(steepest.clamp(-1.0, 1.0));
    if slope > area.max_slope {
        flags |= ACKEE_GROUND_STEEP;
    }
    let mut blocked_by = AckeeEntity::default();
    if area.clearance > 0.0 && count > 0 {
        // From the lowest ground to the clearance over the highest.
        let half = Vec3::new(hx, (highest + area.clearance - lowest) * 0.5, hz);
        let center = Vec3::new(area.center.x, lowest + half.y, area.center.z);
        let ignored = from_abi_entity(area.ignore);
        let found = world.resource::<Physics>().and_then(|physics| {
            (physics.overlap_box(
                center,
                half,
                Quat::from_rotation_y(area.yaw),
                LayerMask(area.layer_mask),
            ))
            .into_iter()
            .find(|e| *e != ignored && world.get::<Terrain>(*e).is_none())
        });
        if let Some(found) = found {
            flags |= ACKEE_GROUND_BLOCKED;
            blocked_by = to_abi_entity(found);
        }
    }
    let known = count > 0;
    AckeeGroundReport {
        flags,
        lowest: if known { lowest } else { 0.0 },
        highest: if known { highest } else { 0.0 },
        mean: (sum / f64::from(count.max(1))) as f32,
        slope,
        blocked_by,
    }
}

pub(crate) fn terrain_level_area(
    _: &mut HostState,
    world: &mut World,
    area: AckeeGroundArea,
    height: f32,
    falloff: f32,
    flags: u32,
) -> bool {
    if !sound(&area) || !height.is_finite() || !falloff.is_finite() || falloff < 0.0 {
        return false;
    }
    edit_terrains(world, |stream, origin| {
        let plot = Plot {
            falloff,
            clear: clearing(flags),
            ..plot_of(&area, origin)
        };
        edit::reshape(stream, &plot, |_, _| height - origin.y)
    })
}

pub(crate) fn terrain_import_heightmap(
    _: &mut HostState,
    world: &mut World,
    path: &str,
    desc: AckeeHeightmapDesc,
) -> bool {
    let numbers = [
        desc.center.x,
        desc.center.y,
        desc.center.z,
        desc.size.x,
        desc.size.y,
        desc.scale,
        desc.sea_level,
        desc.falloff,
        desc.range_low,
        desc.range_high,
    ];
    if numbers.iter().any(|n| !n.is_finite())
        || desc.size.x <= 0.0
        || desc.size.y <= 0.0
        || desc.falloff < 0.0
    {
        return false;
    }
    let file = world
        .resource::<ackee_scene::AssetRoot>()
        .map_or_else(|| path.into(), |root| root.0.join(path));
    let size =
        (desc.raw_width > 0 && desc.raw_height > 0).then_some((desc.raw_width, desc.raw_height));
    let range = (desc.range_low != desc.range_high).then_some((desc.range_low, desc.range_high));
    let map = match Heightmap::read(&file, size, range) {
        Ok(map) if map.width > 1 && map.height > 1 => map,
        Ok(_) => {
            ackee_core::log::error!(path, "a heightmap needs two pixels a side");
            return false;
        }
        Err(error) => {
            ackee_core::log::error!(%error, "no heightmap to lay on the ground");
            return false;
        }
    };
    let value = map.sampler();
    edit_terrains(world, |stream, origin| {
        let plot = Plot {
            center: ackee_terrain::local_xz(desc.center.x, desc.center.z, origin),
            size: (desc.size.x, desc.size.y),
            yaw: 0.0,
            falloff: desc.falloff,
            clear: clearing(desc.flags),
        };
        edit::reshape(stream, &plot, |u, v| {
            desc.center.y - origin.y + (value(u, v) - desc.sea_level) * desc.scale
        })
    })
}
