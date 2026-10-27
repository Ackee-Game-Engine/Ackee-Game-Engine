//! The world editor's model (Phase 77e): a world as a whole, by its streaming cells.
//!
//! [`Editor::world_cells`] reads the document's `world_partition` section and puts every
//! top-level entity that names a grid layer into its cell, with the cell's triangle count and
//! the vertex and index bytes its meshes hold (from the same geometry the scene view picks
//! with), which is what the World panel's minimap draws. A *loading region* keeps the scene
//! view to the cells within a rectangle of them: the streamed entities outside it are hidden,
//! as the outliner's eye hides them, so a 4 km world edits like a 500 m one. Bookmarks are
//! places in the world the camera jumps to, kept in the section so they travel with the scene.
//! [`Editor::build_partition`] writes the partition (cells, index and HLOD) beside the scene,
//! as the cook does.

use std::collections::BTreeMap;

use ackee_engine::ecs::Entity;
use ackee_engine::scene::far_field::{
    BookmarkDesc, CellCoord, CellIndex, CellKey, WorldPartitionDesc,
};

use crate::Editor;

/// Bytes a vertex of the geometry arena takes.
const VERTEX_BYTES: u64 = 56;

/// One cell, as the minimap shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellSummary {
    /// The streamed top-level entities in it.
    pub entities: Vec<Entity>,
    pub triangles: u64,
    pub memory: u64,
}

/// The document's world, by cell.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldCells {
    pub settings: WorldPartitionDesc,
    pub cells: BTreeMap<CellKey, CellSummary>,
    /// The cells' extent, least and greatest, over every layer.
    pub extent: Option<(CellCoord, CellCoord)>,
}

impl WorldCells {
    /// The totals over every cell of a layer (every layer for `None`).
    pub fn totals(&self, layer: Option<&str>) -> (usize, u64, u64) {
        self.cells
            .iter()
            .filter(|(k, _)| layer.is_none_or(|l| k.layer == l))
            .fold((0, 0, 0), |(e, t, m), (_, c)| {
                (e + c.entities.len(), t + c.triangles, m + c.memory)
            })
    }
}

impl Editor {
    /// Changes when the document does (an undo step, or the scene's entities): what a cached
    /// [`WorldCells`] is checked against.
    pub fn world_revision(&self) -> u64 {
        self.history.state_id() ^ ((self.document().entities.len() as u64) << 40)
    }

    /// The entity holding the document's `world_partition` section, and the section.
    pub fn world_partition(&self) -> Option<(Entity, WorldPartitionDesc)> {
        self.hierarchy()
            .into_iter()
            .filter(|row| row.depth == 0)
            .find_map(|row| {
                let settings = self.description(row.entity)?.world_partition?;
                Some((row.entity, settings))
            })
    }

    /// The document's streamed entities by cell, with their counts. `None` without a
    /// `world_partition` section.
    pub fn world_cells(&mut self) -> Option<WorldCells> {
        let (_, settings) = self.world_partition()?;
        let layers = settings.grid_layers();
        let rows: Vec<Entity> = self
            .hierarchy()
            .into_iter()
            .filter(|row| row.depth == 0)
            .map(|row| row.entity)
            .collect();
        let mut cells: BTreeMap<CellKey, CellSummary> = BTreeMap::new();
        for entity in rows {
            let Some(desc) = self.description(entity) else {
                continue;
            };
            let Some(layer) = desc.grid_layer.clone() else {
                continue;
            };
            if !layers.iter().any(|l| l.name == layer) {
                continue;
            }
            let [x, _, z] = desc.transform.translation;
            let key = CellKey {
                layer,
                cell: settings.cell_of(x, z),
            };
            let (triangles, memory) = self.subtree_cost(entity);
            let cell = cells.entry(key).or_default();
            cell.entities.push(entity);
            cell.triangles += triangles;
            cell.memory += memory;
        }
        let extent = cells
            .keys()
            .fold(None, |extent: Option<(CellCoord, CellCoord)>, k| {
                Some(match extent {
                    None => (k.cell, k.cell),
                    Some((lo, hi)) => (
                        CellCoord {
                            x: lo.x.min(k.cell.x),
                            z: lo.z.min(k.cell.z),
                        },
                        CellCoord {
                            x: hi.x.max(k.cell.x),
                            z: hi.z.max(k.cell.z),
                        },
                    ),
                })
            });
        Some(WorldCells {
            settings,
            cells,
            extent,
        })
    }

    /// Triangles and bytes an entity and its children draw.
    fn subtree_cost(&mut self, entity: Entity) -> (u64, u64) {
        let mut stack = vec![entity];
        let (mut triangles, mut memory) = (0, 0);
        while let Some(e) = stack.pop() {
            if let Some((geometry, _)) = self.mesh_geometry(e) {
                triangles += geometry.triangle_count() as u64;
                memory += geometry.positions.len() as u64 * VERTEX_BYTES
                    + geometry.indices.len() as u64 * 4;
            }
            stack.extend_from_slice(ackee_engine::scene::hierarchy::children(&self.world, e));
        }
        (triangles, memory)
    }

    /// Keeps the scene view to the cells from `lo` to `hi` (inclusive, every layer): the
    /// streamed entities outside are hidden and those inside shown. `None` shows them all.
    /// The number hidden.
    pub fn set_loaded_region(&mut self, region: Option<(CellCoord, CellCoord)>) -> usize {
        let Some(world) = self.world_cells() else {
            return 0;
        };
        let (mut shown, mut hidden) = (Vec::new(), Vec::new());
        for (key, cell) in &world.cells {
            let inside = region.is_none_or(|(lo, hi)| {
                (lo.x..=hi.x).contains(&key.cell.x) && (lo.z..=hi.z).contains(&key.cell.z)
            });
            match inside {
                true => shown.extend(&cell.entities),
                false => hidden.extend(&cell.entities),
            }
        }
        self.set_hidden(&shown, false);
        self.set_hidden(&hidden, true);
        hidden.len()
    }

    /// Adds a bookmark where the editor's camera is now, or moves the one of that name there.
    pub fn add_bookmark(&mut self, name: &str) -> Result<(), String> {
        let (entity, _) = self
            .world_partition()
            .ok_or("the scene has no world_partition section")?;
        let camera = self.camera;
        let mark = BookmarkDesc {
            name: name.to_owned(),
            position: camera.focus.to_array(),
            yaw: camera.yaw.to_degrees(),
            pitch: camera.pitch.to_degrees(),
        };
        self.modify(entity, "Add Bookmark", None, |desc| {
            if let Some(section) = desc.world_partition.as_mut() {
                match section.bookmarks.iter_mut().find(|b| b.name == mark.name) {
                    Some(old) => *old = mark,
                    None => section.bookmarks.push(mark),
                }
            }
        })
    }

    /// Removes a bookmark; whether there was one.
    pub fn remove_bookmark(&mut self, name: &str) -> Result<bool, String> {
        let (entity, settings) = self
            .world_partition()
            .ok_or("the scene has no world_partition section")?;
        if !settings.bookmarks.iter().any(|b| b.name == name) {
            return Ok(false);
        }
        self.modify(entity, "Remove Bookmark", None, |desc| {
            if let Some(section) = desc.world_partition.as_mut() {
                section.bookmarks.retain(|b| b.name != name);
            }
        })?;
        Ok(true)
    }

    /// Moves the camera to a bookmark; whether there is one of that name.
    pub fn go_to_bookmark(&mut self, name: &str) -> bool {
        let Some(mark) = self
            .world_partition()
            .and_then(|(_, s)| s.bookmarks.into_iter().find(|b| b.name == name))
        else {
            return false;
        };
        self.camera.focus = mark.position.into();
        self.camera.yaw = mark.yaw.to_radians();
        self.camera.pitch = mark.pitch.to_radians();
        true
    }

    /// Moves the camera over a cell's middle, looking down at it from a cell's height.
    pub fn go_to_cell(&mut self, cell: CellCoord) -> bool {
        let Some((_, settings)) = self.world_partition() else {
            return false;
        };
        let (lo, hi) = settings.cell_square(cell);
        self.camera.focus = [(lo[0] + hi[0]) * 0.5, 0.0, (lo[1] + hi[1]) * 0.5].into();
        self.camera.pitch = -60f32.to_radians();
        self.camera.distance = settings.cell() * 1.2;
        true
    }

    /// Switches a data layer: while playing, in the running game (its entities come or go now,
    /// as `data_layer_set` does); while editing, whether it is on when the scene starts (one
    /// undo step). False for a layer the scene does not declare.
    pub fn set_data_layer(&mut self, name: &str, on: bool) -> Result<bool, String> {
        if !self.is_editing() {
            return Ok(ackee_engine::data_layers::set_active(
                self.world_mut(),
                name,
                on,
            ));
        }
        let (entity, settings) = self
            .world_partition()
            .ok_or("the scene has no world_partition section")?;
        if settings.data_layer(name).is_none() {
            return Ok(false);
        }
        self.modify(entity, "Switch Data Layer", None, |desc| {
            if let Some(section) = desc.world_partition.as_mut()
                && let Some(layer) = section.data_layers.iter_mut().find(|l| l.name == name)
            {
                layer.active = on;
            }
        })?;
        Ok(true)
    }

    /// Writes the scene's partition beside it: each cell's scene, the index and the HLOD, as
    /// the cook writes them. The scene must be saved first (the partition is of the file).
    pub fn build_partition(&mut self) -> Result<CellIndex, String> {
        let path = self.scene_path().ok_or("save the scene first")?;
        let root = self.asset_root().to_path_buf();
        let relative = path
            .strip_prefix(&root)
            .map_err(|_| "the scene is outside the asset directory".to_owned())?
            .to_string_lossy()
            .replace('\\', "/");
        ackee_engine::far_field_build::write_partition(&root, &relative)?
            .ok_or_else(|| "the scene has no world_partition section".to_owned())
    }
}
