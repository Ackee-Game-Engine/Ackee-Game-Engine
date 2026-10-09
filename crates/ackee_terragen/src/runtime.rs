//! Procedural terrain at runtime (Phase 51e and 51i): the biome under a point, and the scatter
//! layers marked `runtime`, which are grown where the game asks rather than stored in the
//! tiles.
//!
//! A terrain's [`TerrainGen`] holds its biome map (`<name>.biome` beside the manifest) with
//! the manifest's biome names, and the scatter files its layer stack names. A runtime layer's
//! points are made cell by cell from the scatter's seed, so [`scatter_near`] gives the same
//! points every run, wherever the player stands; they stand on whatever tiles are streamed in.

use std::path::Path;

use crate::scatter::{GroundSample, Scatter};
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_scene::hierarchy::world_transform;
use ackee_terrain::stack::StackSource;
use ackee_terrain::{BiomeMap, Terrain, TerrainManifest, TerrainStream};

/// A terrain's biome map and runtime scatter.
#[derive(Debug, Clone, Default)]
pub struct TerrainGen {
    pub biome: Option<BiomeMap>,
    pub biome_names: Vec<String>,
    pub scatters: Vec<Scatter>,
}

impl Component for TerrainGen {}

/// Reads what a terrain's manifest names for runtime use: its biome map and its stack's
/// scatter files. `None` for a terrain with neither.
pub fn load(manifest_path: &Path, manifest: &TerrainManifest) -> Option<TerrainGen> {
    let biome = BiomeMap::load(&ackee_terrain::biome_path(manifest_path)).ok();
    let dir = manifest_path.parent().unwrap_or(Path::new(""));
    let scatters: Vec<Scatter> = manifest
        .stack
        .iter()
        .filter_map(|layer| match &layer.source {
            StackSource::Scatter { scatter } => {
                let text = ackee_vfs::read_to_string(dir.join(scatter))
                    .map_err(|error| {
                        ackee_core::log::warn!(%error, scatter, "cannot read a terrain scatter");
                    })
                    .ok()?;
                Scatter::parse(&text)
                    .map_err(|error| {
                        ackee_core::log::warn!(%error, scatter, "cannot parse a terrain scatter");
                    })
                    .ok()
            }
            _ => None,
        })
        .collect();
    (biome.is_some() || !scatters.is_empty()).then(|| TerrainGen {
        biome,
        biome_names: manifest.biomes.clone(),
        scatters,
    })
}

/// Where a world point is on a terrain: metres from its −X −Z corner.
fn corner_metres(
    world: &World,
    entity: Entity,
    terrain: &Terrain,
    depth: f32,
    x: f32,
    z: f32,
) -> (f32, f32) {
    let origin = world_transform(world, entity).map_or(Vec3::ZERO, |t| t.translation);
    (
        x - origin.x + terrain.world_size * 0.5,
        z - origin.z + depth * 0.5,
    )
}

/// The biome under a world point: its index and name (the name may be empty when the manifest
/// lists fewer biomes than the map holds).
pub fn biome_at(world: &World, x: f32, z: f32) -> Option<(u8, String)> {
    for (entity, terrain, generated, stream) in
        world.query_ref::<(Entity, &Terrain, &TerrainGen, &TerrainStream)>()
    {
        let Some(map) = &generated.biome else {
            continue;
        };
        let layout = *stream.0.layout();
        let [width, depth] = layout.extent();
        let (mx, mz) = corner_metres(world, entity, terrain, depth, x, z);
        if mx < 0.0 || mz < 0.0 || mx > width || mz > depth {
            continue;
        }
        let cell = layout.cell_size();
        let index = map.at_sample(mx / cell, mz / cell);
        let name = generated
            .biome_names
            .get(usize::from(index))
            .cloned()
            .unwrap_or_default();
        return Some((index, name));
    }
    None
}

/// A point a runtime scatter layer placed, in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScatterPoint {
    pub position: Vec3,
    pub yaw: f32,
    pub scale: f32,
}

/// The streamed ground of one terrain, as the scatter sees it.
struct StreamedGround<'a> {
    query: ackee_terrain::TerrainQuery<'a, ackee_terrain::TerrainStreamer>,
    half: (f32, f32),
    height_scale: f32,
    cell: f32,
    biome: Option<&'a BiomeMap>,
}

impl StreamedGround<'_> {
    fn local(&self, x: f32, z: f32) -> (f32, f32) {
        (x - self.half.0, z - self.half.1)
    }
}

impl GroundSample for StreamedGround<'_> {
    fn height(&self, x: f32, z: f32) -> f32 {
        let (lx, lz) = self.local(x, z);
        self.query
            .height_at(lx, lz)
            .map_or(f32::NAN, |h| h / self.height_scale)
    }

    fn slope(&self, x: f32, z: f32) -> f32 {
        let (lx, lz) = self.local(x, z);
        self.query
            .normal_at(lx, lz)
            .map_or(90.0, |n| n.y.clamp(-1.0, 1.0).acos().to_degrees())
    }

    fn biome(&self, x: f32, z: f32) -> Option<u8> {
        self.biome
            .map(|map| map.at_sample(x / self.cell, z / self.cell))
    }
}

/// The points runtime scatter layers named `layer` place within `radius` metres of `center`
/// (across the ground), nearest first.
pub fn scatter_near(world: &World, layer: &str, center: Vec3, radius: f32) -> Vec<ScatterPoint> {
    let mut out: Vec<(f32, ScatterPoint)> = Vec::new();
    for (entity, terrain, generated, stream) in
        world.query_ref::<(Entity, &Terrain, &TerrainGen, &TerrainStream)>()
    {
        let layout = *stream.0.layout();
        let [width, depth] = layout.extent();
        let (cx, cz) = corner_metres(world, entity, terrain, depth, center.x, center.z);
        let area = [
            (cx - radius).max(0.0),
            (cz - radius).max(0.0),
            (cx + radius).min(width),
            (cz + radius).min(depth),
        ];
        if area[2] <= area[0] || area[3] <= area[1] {
            continue;
        }
        let ground = StreamedGround {
            query: ackee_terrain::TerrainQuery::new(layout, &stream.0),
            half: (width * 0.5, depth * 0.5),
            height_scale: terrain.height_scale,
            cell: layout.cell_size(),
            biome: generated.biome.as_ref(),
        };
        let offset = Vec3::new(center.x - cx, 0.0, center.z - cz);
        let base = world_transform(world, entity).map_or(0.0, |t| t.translation.y);
        for scatter in &generated.scatters {
            let Some(index) = scatter
                .layers
                .iter()
                .position(|l| l.runtime && l.name == layer)
            else {
                continue;
            };
            for point in scatter
                .cells_in(area)
                .into_iter()
                .flat_map(|cell| scatter.cell_points(cell, &ground, &[], true))
            {
                if point.layer != index {
                    continue;
                }
                let distance = ((point.x - cx).powi(2) + (point.z - cz).powi(2)).sqrt();
                let height = ground.height(point.x, point.z);
                if distance > radius || height.is_nan() {
                    continue;
                }
                out.push((
                    distance,
                    ScatterPoint {
                        position: Vec3::new(
                            point.x + offset.x,
                            base + height * terrain.height_scale,
                            point.z + offset.z,
                        ),
                        yaw: point.yaw,
                        scale: point.scale,
                    },
                ));
            }
        }
    }
    out.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(a.1.position.x.total_cmp(&b.1.position.x))
    });
    out.into_iter().map(|(_, p)| p).collect()
}
