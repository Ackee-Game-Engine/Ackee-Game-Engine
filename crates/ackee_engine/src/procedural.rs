//! Procedural volumes at run time (Phase 79d): a point graph's cells generated around the
//! streaming sources, within a budget, the same on every machine for a seed.
//!
//! An entity whose `procedural` section is marked `runtime` gets a [`ProceduralVolume`] when it
//! is spawned: its graph and everything the graph names, read once. Each frame
//! ([`update_procedural`], after the requests that spawn), each volume:
//!
//! - asks which cells it wants: the cells of its box within its `radius` of a streaming source
//!   (the `streaming_source` entities, or the active camera; Phases 43c and 55), nearest first,
//!   or the cells another system put in its [`ProceduralCellRequests`] (the hook Phase 77's
//!   world-partition cells attach to);
//! - makes at most `budget` of the missing ones, on the CPU, and spawns what they place as
//!   entities of their own (not replicated: every peer makes its own);
//! - despawns the cells it no longer wants.
//!
//! A cell's contents depend only on the graph, the seed and the cell, never on the frame it is
//! made on or on which machine, so a server and its clients that make a cell make the same
//! bytes (`a_generated_cell_is_identical_on_server_and_client`). The ground under a runtime
//! volume is level, at the entity's height: the streamed terrain is not the same on every peer
//! at every frame (each streams around its own camera), and what a cell holds must be.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_pcg::edits::{self, Placed, ProceduralEdit};
use ackee_pcg::stream::{Around, CellSource, plan};
use ackee_pcg::{Library, Place, Plane, PointGraph, Run};
use ackee_scene::format::{EntityDesc, MeshDesc, ProceduralDesc, SceneFile, TransformDesc};
use ackee_scene::hierarchy::world_transform;

/// A runtime volume: its graph, read when the entity was spawned.
#[derive(Debug, Clone)]
pub struct ProceduralVolume {
    pub graph: Arc<PointGraph>,
    pub library: Arc<Library>,
    pub seed: u32,
    pub half_extents: [f32; 3],
    pub budget: u32,
    pub radius: f32,
    pub edits: Vec<ProceduralEdit>,
}

impl Component for ProceduralVolume {}

impl ProceduralVolume {
    /// Reads a `runtime` section's graph from the asset directory.
    pub fn load(desc: &ProceduralDesc, asset_root: &Path) -> Result<Self, String> {
        let (graph, library) = ackee_pcg::load(&asset_root.join(&desc.graph))?;
        Ok(Self {
            seed: desc.seed.unwrap_or(graph.seed),
            graph: Arc::new(graph),
            library: Arc::new(library),
            half_extents: desc.half_extents.map(f32::abs),
            budget: desc.budget.max(1),
            radius: desc.radius.max(0.0),
            edits: desc.edits.clone(),
        })
    }
}

/// One generated cell.
#[derive(Debug, Clone, PartialEq)]
pub struct ProceduralCell {
    /// An FNV-1a hash of the cell's bytes ([`ackee_pcg::CellOutput::hash`]): what a server and
    /// its clients compare.
    pub hash: u64,
    /// The entities it spawned.
    pub entities: Vec<Entity>,
    /// How long the graph took over it, in milliseconds.
    pub ms: f32,
}

/// The cells a volume has made, by cell. On the volume's entity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProceduralCells {
    pub cells: BTreeMap<(i32, i32), ProceduralCell>,
    /// Cells wanted and waiting for a later frame's budget, at the last frame.
    pub waiting: usize,
}

impl Component for ProceduralCells {}

/// Cells another system wants a volume to hold, instead of the cells around the streaming
/// sources: the hook for Phase 77's world-partition streaming cells. In the order to make them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProceduralCellRequests(pub Vec<(i32, i32)>);

impl Component for ProceduralCellRequests {}

/// A runtime volume's cells, the frame's sources being where they are: makes and drops cells
/// within each volume's budget. A game system.
pub fn update_procedural(world: &mut World) {
    let mut volumes: Vec<(Entity, ProceduralVolume)> = world
        .query_ref::<(Entity, &ProceduralVolume)>()
        .map(|(e, v)| (e, v.clone()))
        .collect();
    if volumes.is_empty() {
        return;
    }
    volumes.sort_by_key(|(e, _)| e.to_bits());
    let sources: Vec<[f32; 3]> = crate::level_streaming::sources(world)
        .into_iter()
        .map(|v| v.to_array())
        .collect();
    let Some(root) = world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
    else {
        return;
    };
    for (entity, volume) in volumes {
        let origin = world_transform(world, entity).map_or(Vec3::ZERO, |t| t.translation);
        let o = origin.to_array();
        let h = volume.half_extents;
        let bounds = [
            [o[0] - h[0], o[1] - h[1], o[2] - h[2]],
            [o[0] + h[0], o[1] + h[1], o[2] + h[2]],
        ];
        let wanted = match world.get::<ProceduralCellRequests>(entity) {
            Some(requests) => requests.0.clone(),
            None => Around {
                sources: sources.clone(),
                radius: volume.radius,
                bounds: Some(bounds),
            }
            .wanted(volume.graph.cell),
        };
        let mut made = world
            .get::<ProceduralCells>(entity)
            .cloned()
            .unwrap_or_default();
        let have: BTreeSet<(i32, i32)> = made.cells.keys().copied().collect();
        let step = plan(&wanted, &have, volume.budget as usize);
        for cell in &step.drop {
            if let Some(gone) = made.cells.remove(cell) {
                for e in gone.entities {
                    despawn_tree(world, e);
                }
            }
        }
        let ground = Plane(o[1]);
        let run = Run {
            graph: &volume.graph,
            seed: volume.seed,
            ground: &ground,
            library: &volume.library,
            bounds: Some(bounds),
        };
        for &cell in &step.make {
            let started = std::time::Instant::now();
            let output = match run.cell(cell) {
                Ok(output) => output,
                Err(error) => {
                    ackee_core::log::error!(%error, ?cell, "cannot generate a procedural cell");
                    // Held as made (and empty), so it is not tried again every frame.
                    made.cells.insert(
                        cell,
                        ProceduralCell {
                            hash: 0,
                            entities: Vec::new(),
                            ms: 0.0,
                        },
                    );
                    continue;
                }
            };
            let ms = started.elapsed().as_secs_f32() * 1000.0;
            let generated: Vec<Placed> = output
                .instances
                .iter()
                .map(|i| Placed::from_instance(i, [0.0; 3]))
                .collect();
            let placed = edits::apply(&generated, &world_edits(&volume.edits, o)).placed;
            let entities = placed
                .iter()
                .map(|p| spawn_placed(world, p, &root))
                .collect();
            made.cells.insert(
                cell,
                ProceduralCell {
                    hash: output.hash(),
                    entities,
                    ms,
                },
            );
        }
        made.waiting = step.waiting;
        let _ = world.insert(entity, made);
    }
}

/// A section's edits (relative to the volume's entity) in world metres.
fn world_edits(edits: &[ProceduralEdit], origin: [f32; 3]) -> Vec<ProceduralEdit> {
    edits
        .iter()
        .map(|edit| match edit {
            ProceduralEdit::Moved {
                key,
                translation,
                rotation,
                scale,
            } => ProceduralEdit::Moved {
                key: *key,
                translation: [
                    translation[0] + origin[0],
                    translation[1] + origin[1],
                    translation[2] + origin[2],
                ],
                rotation: *rotation,
                scale: *scale,
            },
            removed => removed.clone(),
        })
        .collect()
}

/// Spawns one placed instance as an entity of its own, at once (waiting for its preload, as a
/// prefab spawn does).
fn spawn_placed(world: &mut World, placed: &Placed, root: &Path) -> Entity {
    let transform = TransformDesc {
        translation: placed.translation,
        rotation: placed.rotation,
        scale: placed.scale,
        ..Default::default()
    };
    let entity = world.spawn_bundle(transform.to_transform());
    let mut desc = EntityDesc {
        name: Some(edits::child_name(&placed.place, placed.key)),
        transform,
        ..Default::default()
    };
    match &placed.place {
        Place::Prefab(path) => {
            crate::preload::wait_for(world, path);
            desc.prefab = Some(path.clone());
        }
        Place::Mesh(path) => desc.mesh = Some(MeshDesc::Gltf(path.clone())),
    }
    let single = SceneFile {
        entities: vec![desc],
        ..Default::default()
    };
    match single.resolve_prefabs(root) {
        Ok(resolved) => {
            crate::game::attach_entity_tree(world, entity, &resolved.entities[0], root);
        }
        Err(error) => ackee_core::log::error!(%error, "cannot spawn a procedural instance"),
    }
    entity
}

fn despawn_tree(world: &mut World, entity: Entity) {
    let children = ackee_scene::hierarchy::children(world, entity).to_vec();
    for child in children {
        despawn_tree(world, child);
    }
    world.despawn(entity);
}
