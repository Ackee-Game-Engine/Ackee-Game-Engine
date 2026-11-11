//! Long views (Phase 77): a world cut into a streaming grid, its far cells drawn as HLOD, and
//! layers of content switched on and off.
//!
//! One entity of a scene carries a [`WorldPartitionDesc`] (the `world_partition` section): the
//! grid's cell size and, per grid layer, how far from a streaming source its cells are kept in
//! the world; the HLOD settings; the data layers and whether each starts on; and the world
//! editor's bookmarks. Top-level entities that name a `grid_layer` stream: [`partition`] takes
//! them out of the scene and puts each into the cell its position falls in, one scene file a
//! cell ([`cell_scene_path`]), listed with what each holds in a [`CellIndex`]. Everything else
//! stays in the persistent scene. An entity's `data_layer` names a [`DataLayerDesc`]; while
//! that layer is off the entity is not in the world, wherever it is.
//!
//! The partition is a pure function of the scene: the same scene gives the same cells to the
//! byte, in key order, which is what lets the cook write them and the editor show them without
//! either disagreeing with the game, and it is what [`CellIndex::source`] checks.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::format::{EntityDesc, SceneError, SceneFile, is_default};

/// The grid layer an entity streams in when it names none of the declared ones.
pub const DEFAULT_GRID_LAYER: &str = "main";

/// What the partition's files are under, beside the scene: `world.ron` → `world.cells`.
pub const CELLS_SUFFIX: &str = ".cells";

/// The index's file name inside the cells directory.
pub const INDEX_FILE: &str = "index.ron";

/// The version [`CellIndex::version`] is written with; an index of another is rebuilt.
pub const INDEX_VERSION: u32 = 1;

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// The world partition: the streaming grid, HLOD, data layers and bookmarks of a scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldPartitionDesc {
    /// The side of a cell, in metres.
    pub cell_size: f32,
    /// Where cell (0, 0) begins on the X and Z axes, in metres.
    #[serde(skip_serializing_if = "is_default")]
    pub origin: [f32; 2],
    /// The grid's layers and their loading ranges. Empty means one layer, `main`, kept within
    /// two cells.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<GridLayerDesc>,
    /// How much farther than its range a cell starts loading, in metres, so that a source
    /// walking at a normal pace finds it loaded when it arrives.
    pub prefetch: f32,
    /// Whether the game's clock waits for a cell that is due but still on the disk (the frame
    /// never does: it is drawn and its input read as always). Off, the cell's entities arrive
    /// when it has loaded, which can be a frame later on a slow disk.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub hold_clock: bool,
    /// Far cells drawn as merged proxies and impostors, or none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hlod: Option<HlodDesc>,
    /// The scene's data layers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub data_layers: Vec<DataLayerDesc>,
    /// Places the world editor jumps to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<BookmarkDesc>,
}

impl Default for WorldPartitionDesc {
    fn default() -> Self {
        Self {
            cell_size: 256.0,
            origin: [0.0, 0.0],
            layers: Vec::new(),
            prefetch: 64.0,
            hold_clock: true,
            hlod: None,
            data_layers: Vec::new(),
            bookmarks: Vec::new(),
        }
    }
}

/// One grid layer: its name and how far from a source its cells stay in the world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridLayerDesc {
    pub name: String,
    /// Metres from a source to a cell's square (on the ground plane) within which the cell is
    /// in the world.
    pub range: f32,
}

impl Default for GridLayerDesc {
    fn default() -> Self {
        Self {
            name: DEFAULT_GRID_LAYER.to_owned(),
            range: 512.0,
        }
    }
}

/// How far cells are drawn while they are not in the world: one merged, simplified proxy mesh
/// a cell, with its materials baked into a texture, and its props that have impostors as
/// instanced impostors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HlodDesc {
    /// The grid layer whose cells get HLOD.
    pub layer: String,
    /// How far from the camera HLOD is drawn at all, in metres; 0 is without limit.
    #[serde(skip_serializing_if = "is_default")]
    pub distance: f32,
    /// Metres inside the layer's range over which a cell's own content dithers in and its
    /// proxy dithers out.
    pub fade: f32,
    /// The proxy's triangle budget, per cell.
    pub triangles: u32,
    /// Texels along each side of one material's swatch in the baked texture.
    pub swatch: u32,
    /// Whether props with an `impostor` section become the HLOD's impostor layer rather than
    /// part of the proxy.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub impostors: bool,
}

impl Default for HlodDesc {
    fn default() -> Self {
        Self {
            layer: DEFAULT_GRID_LAYER.to_owned(),
            distance: 0.0,
            fade: 32.0,
            triangles: 4000,
            swatch: 8,
            impostors: true,
        }
    }
}

/// A data layer: content switched on and off as a whole (night props, a quest's state).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DataLayerDesc {
    pub name: String,
    /// Whether it is on when the scene starts.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub active: bool,
}

impl Default for DataLayerDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            active: true,
        }
    }
}

/// A place the world editor jumps to: where the camera stands and where it looks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BookmarkDesc {
    pub name: String,
    pub position: [f32; 3],
    /// Degrees about Y.
    pub yaw: f32,
    /// Degrees about the camera's right.
    pub pitch: f32,
}

impl WorldPartitionDesc {
    /// The grid's layers: the declared ones, or `main` alone.
    pub fn grid_layers(&self) -> Vec<GridLayerDesc> {
        match self.layers.is_empty() {
            true => vec![GridLayerDesc {
                name: DEFAULT_GRID_LAYER.to_owned(),
                range: self.cell_size.max(1.0) * 2.0,
            }],
            false => self.layers.clone(),
        }
    }

    /// The layer named `name`, if the grid has it.
    pub fn grid_layer(&self, name: &str) -> Option<GridLayerDesc> {
        self.grid_layers().into_iter().find(|l| l.name == name)
    }

    /// The side of a cell, never less than a metre.
    pub fn cell(&self) -> f32 {
        if self.cell_size.is_finite() {
            self.cell_size.max(1.0)
        } else {
            256.0
        }
    }

    /// The cell a point on the ground plane falls in.
    pub fn cell_of(&self, x: f32, z: f32) -> CellCoord {
        let size = self.cell();
        CellCoord {
            x: ((x - self.origin[0]) / size).floor() as i32,
            z: ((z - self.origin[1]) / size).floor() as i32,
        }
    }

    /// A cell's square: its least X and Z and its greatest.
    pub fn cell_square(&self, cell: CellCoord) -> ([f32; 2], [f32; 2]) {
        let size = self.cell();
        let min = [
            self.origin[0] + cell.x as f32 * size,
            self.origin[1] + cell.z as f32 * size,
        ];
        (min, [min[0] + size, min[1] + size])
    }

    /// Metres on the ground plane from a point to a cell's square (0 inside it).
    pub fn distance_to_cell(&self, cell: CellCoord, x: f32, z: f32) -> f32 {
        let (min, max) = self.cell_square(cell);
        let dx = (min[0] - x).max(0.0).max(x - max[0]);
        let dz = (min[1] - z).max(0.0).max(z - max[1]);
        (dx * dx + dz * dz).sqrt()
    }

    /// The cells whose squares are within `range` of a point, in key order.
    pub fn cells_within(&self, x: f32, z: f32, range: f32) -> Vec<CellCoord> {
        let lo = self.cell_of(x - range, z - range);
        let hi = self.cell_of(x + range, z + range);
        let mut out = Vec::new();
        for cx in lo.x..=hi.x {
            for cz in lo.z..=hi.z {
                let cell = CellCoord { x: cx, z: cz };
                if self.distance_to_cell(cell, x, z) <= range {
                    out.push(cell);
                }
            }
        }
        out.sort();
        out
    }

    /// Whether a data layer is declared, and whether it starts on.
    pub fn data_layer(&self, name: &str) -> Option<bool> {
        self.data_layers
            .iter()
            .find(|l| l.name == name)
            .map(|l| l.active)
    }
}

/// A cell of the grid, by its column (X) and row (Z).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
pub struct CellCoord {
    pub x: i32,
    pub z: i32,
}

/// A cell of one grid layer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CellKey {
    pub layer: String,
    pub cell: CellCoord,
}

/// The directory a scene's partition is written under, relative to the asset directory:
/// `levels/world.ron` → `levels/world.cells`.
pub fn cells_dir(scene: &str) -> String {
    let stem = scene.strip_suffix(".ron").unwrap_or(scene);
    format!("{stem}{CELLS_SUFFIX}")
}

/// Whether a path (relative to the asset directory, `/`-separated) is under a partition's
/// directory: the cook's and the editor's output, never a source.
pub fn is_partition_output(path: &str) -> bool {
    path.split('/')
        .any(|part| part.ends_with(CELLS_SUFFIX) && part.len() > CELLS_SUFFIX.len())
}

/// A cell's scene file, relative to the asset directory.
pub fn cell_scene_path(dir: &str, key: &CellKey) -> String {
    format!("{dir}/{}/{}_{}.ron", key.layer, key.cell.x, key.cell.z)
}

/// A cell's HLOD scene file, relative to the asset directory.
pub fn hlod_scene_path(dir: &str, cell: CellCoord) -> String {
    format!("{dir}/hlod/{}_{}.ron", cell.x, cell.z)
}

/// A cell's HLOD proxy model, relative to the asset directory.
pub fn hlod_model_path(dir: &str, cell: CellCoord) -> String {
    format!("{dir}/hlod/{}_{}.glb", cell.x, cell.z)
}

/// What a cell holds, as the index lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CellEntry {
    pub layer: String,
    pub cell: CellCoord,
    /// Its scene, relative to the asset directory.
    pub scene: String,
    /// Top-level entities, and entities counting their children.
    pub roots: u32,
    pub entities: u32,
    /// Triangles its meshes draw at their finest, where the partition could count them (the
    /// cook and the editor can; a bare partition counts none).
    pub triangles: u64,
    /// Bytes of vertex and index data those meshes hold.
    pub memory: u64,
    /// The bounds of its entities' positions, least and greatest.
    pub bounds: [[f32; 3]; 2],
    /// Its HLOD scene, relative to the asset directory, if it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hlod: Option<String>,
    /// The triangles and impostor instances its HLOD draws.
    #[serde(skip_serializing_if = "is_default")]
    pub hlod_triangles: u32,
    #[serde(skip_serializing_if = "is_default")]
    pub hlod_impostors: u32,
}

/// The cells of a partitioned scene: what the game streams and the world editor shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CellIndex {
    pub version: u32,
    /// The hash of what was partitioned ([`source_hash`]), as sixteen hex digits: an index
    /// whose source is not the scene's is stale.
    pub source: String,
    pub cell_size: f32,
    pub origin: [f32; 2],
    pub cells: Vec<CellEntry>,
}

impl CellIndex {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("cell indices always serialize")
    }

    /// The entry of one cell.
    pub fn entry(&self, key: &CellKey) -> Option<&CellEntry> {
        self.cells
            .iter()
            .find(|c| c.layer == key.layer && c.cell == key.cell)
    }
}

/// A scene cut into its persistent part and its cells.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Partition {
    /// The scene without its streamed entities.
    pub persistent: SceneFile,
    /// Each cell's scene, in key order.
    pub cells: BTreeMap<CellKey, SceneFile>,
    /// What was partitioned ([`source_hash`]).
    pub source: u64,
    /// Entities that named a grid layer the partition does not declare, by name or index;
    /// they stay persistent.
    pub unknown_layers: Vec<String>,
}

impl Partition {
    /// The index of these cells under `dir`, counting entities and bounds (triangles and
    /// memory are the caller's to fill in, where it can read the models).
    pub fn index(&self, settings: &WorldPartitionDesc, dir: &str) -> CellIndex {
        let cells = self
            .cells
            .iter()
            .map(|(key, scene)| {
                let mut entities = 0u32;
                let mut lo = [f32::INFINITY; 3];
                let mut hi = [f32::NEG_INFINITY; 3];
                for root in &scene.entities {
                    root.visit(&mut |_| entities += 1);
                    for (axis, value) in root.transform.translation.iter().enumerate() {
                        lo[axis] = lo[axis].min(*value);
                        hi[axis] = hi[axis].max(*value);
                    }
                }
                CellEntry {
                    layer: key.layer.clone(),
                    cell: key.cell,
                    scene: cell_scene_path(dir, key),
                    roots: scene.entities.len() as u32,
                    entities,
                    bounds: [lo, hi],
                    ..Default::default()
                }
            })
            .collect();
        CellIndex {
            version: INDEX_VERSION,
            source: format!("{:016x}", self.source),
            cell_size: settings.cell(),
            origin: settings.origin,
            cells,
        }
    }
}

/// The world partition a scene declares: the first entity's with a `world_partition` section.
pub fn partition_settings(scene: &SceneFile) -> Option<&WorldPartitionDesc> {
    scene
        .entities
        .iter()
        .find_map(|e| e.world_partition.as_ref())
}

/// FNV-1a over bytes, the hash every partition output is named and checked by.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// The hash of what a partition of `scene` holds: the settings and every streamed entity, as
/// RON, in scene order.
pub fn source_hash(scene: &SceneFile, settings: &WorldPartitionDesc) -> u64 {
    let mut text = ron::to_string(settings).unwrap_or_default();
    for entity in &scene.entities {
        if entity.grid_layer.is_some() {
            text.push('\n');
            text.push_str(&ron::to_string(entity).unwrap_or_default());
        }
    }
    fnv(text.as_bytes())
}

/// Cuts a scene into its persistent part and its cells: every top-level entity naming a grid
/// layer the settings declare goes to the cell of that layer its translation falls in.
/// Entities keep their ids, which a cell's own namespace makes unique at run time.
pub fn partition(scene: &SceneFile, settings: &WorldPartitionDesc) -> Partition {
    let layers = settings.grid_layers();
    let mut persistent = SceneFile {
        entities: Vec::new(),
        ..scene.clone()
    };
    let mut cells: BTreeMap<CellKey, SceneFile> = BTreeMap::new();
    let mut unknown = Vec::new();
    for (index, entity) in scene.entities.iter().enumerate() {
        let Some(layer) = entity.grid_layer.as_deref() else {
            persistent.entities.push(entity.clone());
            continue;
        };
        if !layers.iter().any(|l| l.name == layer) {
            unknown.push(entity.name.clone().unwrap_or_else(|| format!("#{index}")));
            persistent.entities.push(entity.clone());
            continue;
        }
        let [x, _, z] = entity.transform.translation;
        let key = CellKey {
            layer: layer.to_owned(),
            cell: settings.cell_of(x, z),
        };
        cells.entry(key).or_default().entities.push(entity.clone());
    }
    Partition {
        persistent,
        cells,
        source: source_hash(scene, settings),
        unknown_layers: unknown,
    }
}

/// The entities of a scene file's top level that a data layer holds back: the layer each
/// names, where it names one.
pub fn data_layer_of(entity: &EntityDesc) -> Option<&str> {
    entity.data_layer.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str, x: f32, z: f32, layer: Option<&str>) -> EntityDesc {
        let mut e = EntityDesc {
            name: Some(name.to_owned()),
            grid_layer: layer.map(str::to_owned),
            ..Default::default()
        };
        e.transform.translation = [x, 0.0, z];
        e
    }

    fn settings() -> WorldPartitionDesc {
        WorldPartitionDesc {
            cell_size: 100.0,
            layers: vec![
                GridLayerDesc {
                    name: "main".into(),
                    range: 200.0,
                },
                GridLayerDesc {
                    name: "detail".into(),
                    range: 50.0,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn cells_and_distances_are_on_the_ground_plane() {
        let s = settings();
        assert_eq!(s.cell_of(0.0, 0.0), CellCoord { x: 0, z: 0 });
        assert_eq!(s.cell_of(-0.1, 199.9), CellCoord { x: -1, z: 1 });
        assert_eq!(
            s.distance_to_cell(CellCoord { x: 0, z: 0 }, 50.0, 50.0),
            0.0
        );
        assert_eq!(
            s.distance_to_cell(CellCoord { x: 2, z: 0 }, 50.0, 50.0),
            150.0
        );
        let near = s.cells_within(50.0, 50.0, 60.0);
        assert_eq!(near.len(), 5, "the corners are 70.7 m away: {near:?}");
        assert!(near.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_partition_puts_streamed_entities_in_their_cells_and_is_stable() {
        let s = settings();
        let mut scene = SceneFile::default();
        scene.entities.push(EntityDesc {
            name: Some("World".into()),
            world_partition: Some(s.clone()),
            ..Default::default()
        });
        scene.entities.push(at("tree", 10.0, 10.0, Some("main")));
        scene
            .entities
            .push(at("rock", 150.0, -20.0, Some("detail")));
        scene.entities.push(at("sun", 0.0, 0.0, None));
        scene.entities.push(at("lost", 0.0, 0.0, Some("nowhere")));
        let p = partition(&scene, &s);
        let names: Vec<_> = p
            .persistent
            .entities
            .iter()
            .map(|e| e.name.clone().unwrap())
            .collect();
        assert_eq!(names, ["World", "sun", "lost"]);
        assert_eq!(p.unknown_layers, ["lost"]);
        assert_eq!(p.cells.len(), 2);
        let detail = CellKey {
            layer: "detail".into(),
            cell: CellCoord { x: 1, z: -1 },
        };
        assert_eq!(p.cells[&detail].entities[0].name.as_deref(), Some("rock"));
        assert_eq!(p, partition(&scene, &s), "the same scene, the same cells");
        let index = p.index(&s, &cells_dir("levels/world.ron"));
        assert_eq!(index.cells[1].scene, "levels/world.cells/main/0_0.ron");
        assert_eq!(index.source, format!("{:016x}", p.source));
        let text = index.to_ron();
        assert_eq!(CellIndex::parse(&text, Path::new("i")).unwrap(), index);
        // Moving a streamed entity changes the source; moving a persistent one does not.
        scene.entities[3].transform.translation[0] = 5.0;
        assert_eq!(partition(&scene, &s).source, p.source);
        scene.entities[1].transform.translation[0] = 5.0;
        assert_ne!(partition(&scene, &s).source, p.source);
    }

    #[test]
    fn partition_outputs_are_recognised() {
        assert!(is_partition_output("levels/world.cells/main/0_0.ron"));
        assert!(is_partition_output("world.cells/index.ron"));
        assert!(!is_partition_output("levels/world.ron"));
        assert!(!is_partition_output(".cells/x"));
    }

    #[test]
    fn a_default_section_reads_as_written() {
        let desc = WorldPartitionDesc::default();
        let text = ron::to_string(&desc).unwrap();
        let back: WorldPartitionDesc = ron::from_str(&text).unwrap();
        assert_eq!(back, desc);
        let read: WorldPartitionDesc = ron::from_str("()").unwrap();
        assert_eq!(read, desc);
        assert_eq!(desc.grid_layers()[0].range, 512.0);
    }
}
