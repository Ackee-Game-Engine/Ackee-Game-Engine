//! The streaming grid (Phase 77c) and its HLOD (77b), at run time.
//!
//! A scene with a `world_partition` section streams its grid layers' entities by cell. When it
//! spawns ([`install`]) the entities that name a grid layer are held back from the world and
//! the cells come from one of two places: the partition written beside the scene
//! (`<scene>.cells/`, by the cook or the world editor), when its index's source hash is the
//! scene's, or else a partition made in memory as the scene loads. Each frame
//! ([`update_world_grid`], after the scripts and the streaming volumes, before the preloads
//! move along) every grid layer measures its cells against the streaming sources -- the
//! entities with a `streaming_source`, or the active camera, as Phase 43's volumes do:
//!
//! - a cell within its layer's range plus the partition's `prefetch` starts loading: its scene
//!   is read and parsed on the I/O workers and its models and textures are preloaded
//!   ([`ackee_scene::AssetPreloads`]); a memory cell is loaded already;
//! - a cell within the range is *due*. Due cells join the world as added scenes (Phase 43a), all
//!   of them in key order in the frame the last of them has loaded, in namespaces the grid
//!   hands out by its own count, so which entities a frame holds and the ids they carry depend
//!   only on where the sources were;
//! - **no frame waits for the disk.** While a due cell is still loading, the grid holds the
//!   game's clock ([`ackee_core::Time::set_held`]): the frame is drawn and its input read as
//!   always, its game delta is zero and the fixed step runs no steps, so nothing that moves by
//!   the game's time moves until the cell is in. A slow disk makes the wait longer, in frames,
//!   and never makes a tick hold anything different. `hold_clock: false` lets the clock run and
//!   the cell's entities arrive when it has loaded; a networked session never holds the clock
//!   (it is the session's), and its clients take the server's cells with its scene list;
//! - a cell farther than the range plus the prefetch leaves the world.
//!
//! **HLOD.** With an `hlod` section and a partition on the disk that has HLOD, every cell of
//! the HLOD layer within the HLOD distance of the camera, whose own content is not in the world,
//! draws its HLOD scene instead: one merged proxy mesh with the cell's materials baked into a
//! texture, and its impostor layer (props that carry an impostor, drawn as impostors). The HLOD
//! is read on the I/O workers like a cell and joins the frame it has loaded; it is never held
//! for. When the cell itself arrives, over the HLOD's `fade` metres inside the layer's range
//! its content dithers in while the proxy dithers out, by the appearance override's ordered
//! dither in sixteen steps with complementary offsets (ADR 0070), so that each pixel of the
//! crossing is drawn by exactly one of the two; past the fade the HLOD goes. HLOD is drawing,
//! not gameplay: a run without a renderer has none, it is never saved, never sent to a client
//! and changes no report.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_render::{Appearance, Camera};
use ackee_scene::far_field::{
    CellCoord, CellIndex, CellKey, INDEX_FILE, INDEX_VERSION, WorldPartitionDesc, cell_scene_path,
    cells_dir, partition, partition_settings, source_hash,
};
use ackee_scene::format::SceneFile;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::ids::{MAX_NAMESPACES, namespace_of};
use ackee_scene::{AddedScenes, AssetPreloads, PreloadState, SceneId};
use ackee_vfs::Pending;

use crate::game::GameAssets;

/// Where the grid's cells come from.
#[derive(Debug, Clone)]
pub enum GridSource {
    /// Written beside the scene: each cell's scene file, and the index listing them.
    Disk(CellIndex),
    /// Partitioned as the scene loaded: no HLOD, nothing read.
    Memory(BTreeMap<CellKey, SceneFile>),
}

/// How far a cell has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellState {
    /// Being read on the I/O workers, or its preload still decoding.
    Loading,
    /// Read and decoded: it joins the world once it is due.
    Loaded,
    /// In the world as the added scene with this handle, in this namespace.
    Added { handle: u32, namespace: u64 },
}

/// What the grid has done so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GridStats {
    /// Frames the grid held the game's clock for, waiting for a due cell.
    pub held_frames: u64,
    /// Whether it is holding it now.
    pub held: bool,
    pub reads: u64,
    /// Of those, the ones for where a source was about to be ([`crate::look_ahead`]).
    pub reads_ahead: u64,
    pub adds: u64,
    pub removes: u64,
    /// HLOD scenes shown and taken away.
    pub hlods_shown: u64,
    pub hlods_hidden: u64,
}

/// A cell's HLOD, as far as it has got.
enum HlodState {
    Loading(Pending<Result<SceneFile, String>>),
    Loaded(Box<SceneFile>),
    Shown(Vec<Entity>),
}

impl std::fmt::Debug for HlodState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loading(_) => f.write_str("Loading"),
            Self::Loaded(_) => f.write_str("Loaded"),
            Self::Shown(e) => write!(f, "Shown({})", e.len()),
        }
    }
}

/// The streaming grid of the scene in the world. A world resource.
#[derive(Debug)]
pub struct WorldGrid {
    pub settings: WorldPartitionDesc,
    /// The partition's directory, relative to the asset directory.
    pub dir: String,
    pub source: GridSource,
    /// The cells it is loading or holds, in key order.
    pub cells: BTreeMap<CellKey, CellState>,
    pub stats: GridStats,
    reads: BTreeMap<CellKey, Pending<Result<SceneFile, String>>>,
    loaded: BTreeMap<CellKey, SceneFile>,
    /// Scenes handed to the end of the frame's adds, by path.
    handed: BTreeMap<String, SceneFile>,
    /// Namespaces the grid has let go of, to hand out again lowest first, and the next one it
    /// has never used (counted down from the top, away from where other added scenes start).
    free: BTreeSet<u64>,
    next_namespace: u64,
    hlods: BTreeMap<CellCoord, HlodState>,
    /// The plan a hold of the clock waits to carry out.
    held_plan: Option<Plan>,
    /// Whether the cells a save brought back as added scenes have been taken over.
    adopted: bool,
    /// The content share (sixteenths) each cell's crossing was last drawn at.
    fades: BTreeMap<CellCoord, u32>,
}

/// Spawns a partitioned scene whole, streamed entities and all, with no grid: what baking a
/// scene's navigation wants. A world resource.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpawnWhole;

/// Reads in progress past which no cell is read ahead.
pub const MAX_READS_AHEAD: usize = 12;

/// HLOD scenes loaded at once, at most.
pub const MAX_HLOD_LOADS: usize = 4;

/// Marks an entity of an HLOD scene, with the cell it stands in for. Never saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hlod(pub CellCoord);

impl Component for Hlod {}

/// The appearance a cell's root entity had before its crossing dithered it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FadeSaved(Option<Appearance>);

impl Component for FadeSaved {}

impl WorldGrid {
    /// A grid over `source` for the partition in `dir`.
    pub fn new(settings: WorldPartitionDesc, dir: String, source: GridSource) -> Self {
        Self {
            settings,
            dir,
            source,
            cells: BTreeMap::new(),
            stats: GridStats::default(),
            reads: BTreeMap::new(),
            loaded: BTreeMap::new(),
            handed: BTreeMap::new(),
            free: BTreeSet::new(),
            next_namespace: MAX_NAMESPACES,
            hlods: BTreeMap::new(),
            held_plan: None,
            adopted: false,
            fades: BTreeMap::new(),
        }
    }

    /// Every cell the partition has, in key order.
    pub fn all_cells(&self) -> Vec<CellKey> {
        match &self.source {
            GridSource::Disk(index) => {
                let mut keys: Vec<CellKey> = index
                    .cells
                    .iter()
                    .map(|c| CellKey {
                        layer: c.layer.clone(),
                        cell: c.cell,
                    })
                    .collect();
                keys.sort();
                keys
            }
            GridSource::Memory(cells) => cells.keys().cloned().collect(),
        }
    }

    /// Whether anything is on its way in: a cell being read or decoded, or an HLOD scene.
    pub fn loading(&self) -> bool {
        self.cells.values().any(|s| *s == CellState::Loading)
            || self
                .hlods
                .values()
                .any(|s| !matches!(s, HlodState::Shown(_)))
    }

    fn has(&self, key: &CellKey) -> bool {
        match &self.source {
            GridSource::Disk(index) => index.entry(key).is_some(),
            GridSource::Memory(cells) => cells.contains_key(key),
        }
    }

    /// A cell's scene file, relative to the asset directory.
    pub fn path(&self, key: &CellKey) -> String {
        match &self.source {
            GridSource::Disk(index) => index
                .entry(key)
                .map(|c| c.scene.clone())
                .unwrap_or_else(|| cell_scene_path(&self.dir, key)),
            GridSource::Memory(_) => cell_scene_path(&self.dir, key),
        }
    }

    /// The state of the cell of `layer` a point (on the ground plane, absolute) falls in:
    /// `None` where the partition has no such cell or the grid has not asked for it.
    pub fn state_at(&self, layer: &str, x: f32, z: f32) -> Option<CellState> {
        let key = CellKey {
            layer: layer.to_owned(),
            cell: self.settings.cell_of(x, z),
        };
        self.cells.get(&key).copied()
    }

    /// The state of the cell of `layer` a point (absolute) falls in: `None` where the
    /// partition has no such cell, `Some(None)` where the grid has not asked for it.
    pub fn cell_at(&self, layer: &str, x: f32, z: f32) -> Option<Option<CellState>> {
        let key = CellKey {
            layer: layer.to_owned(),
            cell: self.settings.cell_of(x, z),
        };
        self.has(&key).then(|| self.cells.get(&key).copied())
    }

    /// Whether every cell of every layer around a point is in the world: what a spawn there
    /// waits for (gameplay's "is it safe to teleport here").
    pub fn ready_at(&self, x: f32, z: f32) -> bool {
        self.settings.grid_layers().iter().all(|layer| {
            self.settings
                .cells_within(x, z, 0.0)
                .into_iter()
                .map(|cell| CellKey {
                    layer: layer.name.clone(),
                    cell,
                })
                .filter(|key| self.has(key))
                .all(|key| matches!(self.cells.get(&key), Some(CellState::Added { .. })))
        })
    }

    fn take_namespace(&mut self, added: &AddedScenes) -> Option<u64> {
        let taken = |n: u64| added.scenes.iter().any(|s| s.namespace == n);
        if let Some(&n) = self.free.iter().find(|&&n| !taken(n)) {
            self.free.remove(&n);
            return Some(n);
        }
        while self.next_namespace >= 1 {
            let n = self.next_namespace;
            self.next_namespace -= 1;
            if !taken(n) {
                return Some(n);
            }
        }
        None
    }
}

/// Sets the scene's grid up as it spawns and gives back the scene without its streamed
/// entities. A scene without a `world_partition` section is handed back as it is, and any grid
/// of the scene before goes.
///
/// `scene` is resolved (prefabs merged). A save's streamed entities are in its added scenes'
/// namespaces and stay where they are: only the main namespace's are held back.
pub fn install(world: &mut World, scene: SceneFile, asset_root: &Path) -> SceneFile {
    clear(world);
    let Some(settings) = partition_settings(&scene).cloned() else {
        return scene;
    };
    if world.contains_resource::<SpawnWhole>() {
        return scene;
    }
    let relative = world
        .resource::<GameAssets>()
        .and_then(|assets| {
            assets
                .scene
                .strip_prefix(&assets.root)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        })
        .unwrap_or_else(|| "scene.ron".to_owned());
    let dir = cells_dir(&relative);
    let streams = |e: &ackee_scene::format::EntityDesc| {
        e.grid_layer.is_some() && e.id.is_none_or(|id| namespace_of(id) == 0)
    };
    // What was partitioned: this scene, or (a save, whose streamed entities are not in it) the
    // scene file itself.
    let original = if scene.entities.iter().any(streams) {
        scene.clone()
    } else {
        world
            .resource::<GameAssets>()
            .and_then(|assets| SceneFile::load(&assets.scene).ok())
            .and_then(|file| file.resolve_prefabs(asset_root).ok())
            .unwrap_or_else(|| scene.clone())
    };
    let hash = format!("{:016x}", source_hash(&original, &settings));
    let index = CellIndex::load(&asset_root.join(&dir).join(INDEX_FILE)).ok();
    let source = match index {
        Some(index) if index.version == INDEX_VERSION && index.source == hash => {
            GridSource::Disk(index)
        }
        stale => {
            if stale.is_some() {
                ackee_core::log::warn!(%dir, "the partition on disk is not this scene's; partitioning in memory (cook or rebuild it)");
            }
            GridSource::Memory(partition(&original, &settings).cells)
        }
    };
    let cells = match &source {
        GridSource::Disk(index) => index.cells.len(),
        GridSource::Memory(cells) => cells.len(),
    };
    // A section with data layers or bookmarks and nothing streamed has no grid.
    if cells == 0 {
        return scene;
    }
    ackee_core::log::info!(%dir, cells, on_disk = matches!(source, GridSource::Disk(_)), "streaming grid");
    world.insert_resource(WorldGrid::new(settings, dir, source));
    SceneFile {
        entities: scene.entities.into_iter().filter(|e| !streams(e)).collect(),
        ..scene
    }
}

/// Takes the grid away with its HLOD and lets go of the clock: the scene it streamed is gone.
pub fn clear(world: &mut World) {
    let Some(grid) = world.remove_resource::<WorldGrid>() else {
        return;
    };
    for state in grid.hlods.into_values() {
        if let HlodState::Shown(entities) = state {
            for entity in entities {
                crate::game::despawn_entity(world, entity);
            }
        }
    }
    if let Some(time) = world.resource_mut::<ackee_core::Time>() {
        time.set_held(false);
    }
}

/// The scene of a grid cell that is joining the world, for the end of the frame's adds: the
/// one the grid read, or a memory cell. `None` for a path that is not a grid cell's.
pub fn cell_scene(world: &mut World, path: &str) -> Option<SceneFile> {
    let grid = world.resource_mut::<WorldGrid>()?;
    if let Some(scene) = grid.handed.remove(path) {
        return Some(scene);
    }
    match &grid.source {
        GridSource::Memory(cells) => cells
            .iter()
            .find(|(key, _)| cell_scene_path(&grid.dir, key) == path)
            .map(|(_, scene)| scene.clone()),
        GridSource::Disk(_) => None,
    }
}

/// The sources' positions, absolute (where the world's origin has moved, Phase 55c).
fn absolute_sources(world: &World) -> Vec<Vec3> {
    let origin = world
        .resource::<ackee_scene::world_origin::WorldOrigin>()
        .copied();
    crate::level_streaming::sources(world)
        .into_iter()
        .map(|p| absolute(origin, p))
        .collect()
}

fn absolute(origin: Option<ackee_scene::world_origin::WorldOrigin>, p: Vec3) -> Vec3 {
    match origin {
        Some(origin) if origin.moved() => {
            let [x, y, z] = origin.absolute(p);
            Vec3::new(x as f32, y as f32, z as f32)
        }
        _ => p,
    }
}

/// Where the active camera is, absolute: what HLOD is measured from. The first source where
/// there is no camera.
fn camera_position(world: &World) -> Option<Vec3> {
    let origin = world
        .resource::<ackee_scene::world_origin::WorldOrigin>()
        .copied();
    let mut cameras: Vec<Entity> = world
        .query_ref::<(Entity, &Camera)>()
        .filter(|(_, c)| c.active)
        .map(|(e, _)| e)
        .collect();
    cameras.sort_by_key(|e| e.to_bits());
    cameras
        .first()
        .and_then(|&e| world_transform(world, e))
        .map(|t| absolute(origin, t.translation))
        .or_else(|| absolute_sources(world).first().copied())
}

/// Loads, adds and removes the grid's cells by where the sources are, holds the clock for a due
/// cell still on the disk, and draws the far cells' HLOD. Runs in `Update`, after the scripts
/// and the streaming volumes, before the preloads move along.
pub fn update_world_grid(world: &mut World) {
    if !world.contains_resource::<WorldGrid>() {
        return;
    }
    let role = world.resource::<ackee_net::NetRole>().copied();
    let authority = role.is_none_or(|r| r.has_authority());
    let networked = role.is_some_and(|r| r.is_networked());
    world.resource_scope::<WorldGrid, _>(|world, grid| {
        // A networked client's cells are the server's (its scene list), as its levels are.
        if authority {
            stream(world, grid, !networked);
        }
        if !ackee_render::is_headless(world) {
            draw_hlod(world, grid);
        }
    });
}

/// What the cells should be: the ones within reach (loading or in), and the ones due (in).
type Plan = (BTreeSet<CellKey>, BTreeSet<CellKey>);

/// The cells the sources ask for now.
fn plan(world: &World, grid: &WorldGrid) -> Plan {
    let sources = absolute_sources(world);
    let mut wanted = BTreeSet::new();
    let mut due = BTreeSet::new();
    for layer in grid.settings.grid_layers() {
        let reach = layer.range.max(0.0);
        for source in &sources {
            for cell in grid.settings.cells_within(
                source.x,
                source.z,
                reach + grid.settings.prefetch.max(0.0),
            ) {
                let key = CellKey {
                    layer: layer.name.clone(),
                    cell,
                };
                if !grid.has(&key) {
                    continue;
                }
                if grid.settings.distance_to_cell(cell, source.x, source.z) <= reach {
                    due.insert(key.clone());
                }
                wanted.insert(key);
            }
        }
    }
    (wanted, due)
}

/// The cells the sources will be within reach of if they keep travelling as they do, soonest
/// first. They are loaded and no more: which cells are in the world is [`plan`]'s alone to say.
fn plan_ahead(world: &World, grid: &WorldGrid, wanted: &BTreeSet<CellKey>) -> Vec<CellKey> {
    let origin = (world.resource::<ackee_scene::world_origin::WorldOrigin>()).copied();
    let mut steps: Vec<(u32, Vec3)> = Vec::new();
    for (source, at) in crate::level_streaming::source_entities(world) {
        let at = absolute(origin, at);
        let places = crate::look_ahead::places(world, source, grid.settings.cell_size * 0.5);
        steps.extend((0..).zip(places.into_iter().map(|by| at + by)));
    }
    steps.sort_by_key(|(step, _)| *step);
    let mut ahead = Vec::new();
    let mut seen = BTreeSet::new();
    for (_, at) in steps {
        for layer in grid.settings.grid_layers() {
            for cell in (grid.settings).cells_within(at.x, at.z, layer.range.max(0.0)) {
                let key = CellKey {
                    layer: layer.name.clone(),
                    cell,
                };
                if !wanted.contains(&key) && grid.has(&key) && seen.insert(key.clone()) {
                    ahead.push(key);
                }
            }
        }
    }
    ahead
}

fn stream(world: &mut World, grid: &mut WorldGrid, may_hold: bool) {
    // While the clock is held, the plan is the one the hold began with: no tick has run since,
    // so nothing the sources did meanwhile (input moves them; the game's clock does not) may
    // change what the next tick finds, which is what keeps it the tick a fast disk gives.
    if !grid.adopted {
        adopt_saved_cells(world, grid);
    }
    let (wanted, due) = match grid.held_plan.take() {
        Some(plan) => plan,
        None => plan(world, grid),
    };
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    if world.resource::<AssetPreloads>().is_none() {
        world.insert_resource(AssetPreloads::default());
    }
    if world.resource::<AddedScenes>().is_none() {
        world.insert_resource(AddedScenes::default());
    }

    let ahead = plan_ahead(world, grid, &wanted);

    // Start loading what has come within reach, then what is about to, a few at a time so that
    // it is never in the way of what is needed now.
    for (key, early) in
        (wanted.iter().map(|key| (key, false))).chain(ahead.iter().map(|k| (k, true)))
    {
        if grid.cells.contains_key(key) {
            continue;
        }
        if early && grid.reads.len() >= MAX_READS_AHEAD {
            break;
        }
        let path = grid.path(key);
        match &grid.source {
            GridSource::Memory(cells) => {
                grid.loaded.insert(key.clone(), cells[key].clone());
                grid.cells.insert(key.clone(), CellState::Loaded);
            }
            GridSource::Disk(_) => {
                let file = root.join(&path);
                grid.reads.insert(
                    key.clone(),
                    ackee_vfs::spawn_blocking(move || {
                        SceneFile::load(&file).map_err(|e| e.to_string())
                    }),
                );
                if let Some(preloads) = world.resource_mut::<AssetPreloads>() {
                    preloads.request(&path);
                }
                grid.stats.reads += 1;
                grid.stats.reads_ahead += u64::from(early);
                grid.cells.insert(key.clone(), CellState::Loading);
            }
        }
    }
    // Without a renderer the preloads' own system does not run (it holds the renderer); the
    // grid moves its preloads along itself, never waiting for one.
    if ackee_render::is_headless(world) {
        crate::preload::update_preloads(world);
    }
    // Move the reads along, never waiting for one.
    let finished: Vec<CellKey> = grid
        .reads
        .iter_mut()
        .filter_map(|(key, pending)| {
            let result = pending.try_take()?;
            Some((key.clone(), result))
        })
        .map(|(key, result)| {
            match result {
                Ok(scene) => {
                    grid.loaded.insert(key.clone(), scene);
                }
                Err(error) => {
                    ackee_core::log::error!(%error, layer = %key.layer, x = key.cell.x, z = key.cell.z, "a grid cell could not be read");
                    grid.loaded.insert(key.clone(), SceneFile::default());
                }
            }
            key
        })
        .collect();
    for key in finished {
        grid.reads.remove(&key);
    }
    let preloads = world.resource::<AssetPreloads>();
    for (key, state) in grid.cells.iter_mut() {
        if *state == CellState::Loading && grid.loaded.contains_key(key) {
            let path = match &grid.source {
                GridSource::Disk(index) => index.entry(key).map(|c| c.scene.clone()),
                GridSource::Memory(_) => None,
            };
            let decoding = path.is_some_and(|path| {
                preloads.and_then(|p| p.state(&path)) == Some(PreloadState::Loading)
            });
            if !decoding {
                *state = CellState::Loaded;
            }
        }
    }

    // Let go of what is out of reach.
    let gone: Vec<CellKey> = grid
        .cells
        .iter()
        .filter(|(key, state)| {
            // One that is in the world leaves it by where the sources are, wherever they go.
            let held = !matches!(state, CellState::Added { .. }) && ahead.contains(key);
            !wanted.contains(*key) && !held
        })
        .map(|(key, _)| key.clone())
        .collect();
    for key in gone {
        let state = grid.cells.remove(&key);
        grid.reads.remove(&key);
        grid.loaded.remove(&key);
        if let Some(CellState::Added { handle, namespace }) = state {
            crate::added_scenes::remove_scene(world, handle);
            grid.free.insert(namespace);
            grid.stats.removes += 1;
            ackee_core::log::debug!(layer = %key.layer, x = key.cell.x, z = key.cell.z, "cell streamed out");
        }
    }

    // Add what is due, all together and in key order once all of it has loaded.
    let waiting: Vec<&CellKey> = due
        .iter()
        .filter(|key| !matches!(grid.cells.get(*key), Some(CellState::Added { .. })))
        .collect();
    let blocked = waiting
        .iter()
        .any(|key| grid.cells.get(*key) != Some(&CellState::Loaded));
    let hold = blocked && may_hold && grid.settings.hold_clock;
    if !hold {
        let ready: Vec<CellKey> = waiting
            .into_iter()
            .filter(|key| grid.cells.get(*key) == Some(&CellState::Loaded))
            .cloned()
            .collect();
        for key in ready {
            add_cell(world, grid, &key);
        }
    }
    grid.stats.held = hold;
    if hold {
        grid.stats.held_frames += 1;
        grid.held_plan = Some((wanted, due));
    }
    if world.resource::<ackee_core::Time>().is_none() {
        world.insert_resource(ackee_core::Time::default());
    }
    world
        .resource_mut::<ackee_core::Time>()
        .expect("inserted above")
        .set_held(hold);
}

/// A save's added scenes include the cells that were in when it was written: they are the
/// grid's again, kept or let go by where the sources are like any other.
fn adopt_saved_cells(world: &World, grid: &mut WorldGrid) {
    grid.adopted = true;
    let Some(added) = world.resource::<AddedScenes>() else {
        return;
    };
    let paths: BTreeMap<String, CellKey> = grid
        .all_cells()
        .into_iter()
        .map(|key| (grid.path(&key), key))
        .collect();
    for scene in &added.scenes {
        if let Some(key) = paths.get(&scene.path) {
            grid.cells.insert(
                key.clone(),
                CellState::Added {
                    handle: scene.handle,
                    namespace: scene.namespace,
                },
            );
        }
    }
}

fn add_cell(world: &mut World, grid: &mut WorldGrid, key: &CellKey) {
    let path = grid.path(key);
    let Some(scene) = grid.loaded.remove(key) else {
        return;
    };
    let added = world.resource_mut::<AddedScenes>().expect("inserted above");
    // A cell a save brought back is the grid's again.
    if let Some(s) = added.scenes.iter().find(|s| s.path == path) {
        grid.cells.insert(
            key.clone(),
            CellState::Added {
                handle: s.handle,
                namespace: s.namespace,
            },
        );
        return;
    }
    let Some(namespace) = grid.take_namespace(added) else {
        ackee_core::log::warn!(%path, "no namespace is free for the cell");
        grid.loaded.insert(key.clone(), scene);
        return;
    };
    let added = world.resource_mut::<AddedScenes>().expect("inserted above");
    let Some(handle) = added.add_in(namespace, &path) else {
        grid.free.insert(namespace);
        grid.loaded.insert(key.clone(), scene);
        return;
    };
    grid.handed.insert(path, scene);
    grid.cells
        .insert(key.clone(), CellState::Added { handle, namespace });
    grid.stats.adds += 1;
}

/// The content share, in sixteenths of the dither, a cell `distance` from the camera is drawn
/// with while it crosses from its HLOD: 0 at the layer's range, 16 a `fade` inside it.
pub fn crossing_share(range: f32, fade: f32, distance: f32) -> u32 {
    let t = ((range - distance) / fade.max(1e-3)).clamp(0.0, 1.0);
    (t * 16.0).round() as u32
}

/// The appearances a crossing at `share` sixteenths gives the cell's content and its HLOD:
/// complementary cells of the same ordered dither, so each pixel is one or the other's.
pub fn crossing_appearances(share: u32) -> (Appearance, Appearance) {
    let share = share.min(16);
    let content = Appearance {
        opacity: share as f32 / 16.0,
        dither: 0,
        ..Appearance::PLAIN
    };
    let hlod = Appearance {
        opacity: (16 - share) as f32 / 16.0,
        dither: (16 - share) % 16,
        ..Appearance::PLAIN
    };
    (content, hlod)
}

fn draw_hlod(world: &mut World, grid: &mut WorldGrid) {
    let Some(hlod) = grid.settings.hlod.clone() else {
        return;
    };
    let GridSource::Disk(index) = &grid.source else {
        return;
    };
    let Some(range) = grid.settings.grid_layer(&hlod.layer).map(|l| l.range) else {
        return;
    };
    let Some(camera) = camera_position(world) else {
        return;
    };
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    let mut entries: Vec<(f32, CellCoord, String, String)> = index
        .cells
        .iter()
        .filter(|c| c.layer == hlod.layer)
        .filter_map(|c| {
            let distance = grid.settings.distance_to_cell(c.cell, camera.x, camera.z);
            Some((distance, c.cell, c.hlod.clone()?, c.scene.clone()))
        })
        .collect();
    // Nearest first, and only a few at a time -- one while cells are loading -- so the HLOD
    // never queues the I/O workers up ahead of the content the grid is waiting for.
    entries.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let cells_loading = grid.cells.values().any(|s| *s == CellState::Loading);
    let room = if cells_loading { 1 } else { MAX_HLOD_LOADS };
    let mut in_flight = grid
        .hlods
        .values()
        .filter(|s| !matches!(s, HlodState::Shown(_)))
        .count();
    for (distance, cell, hlod_path, scene_path) in entries {
        let within = hlod.distance <= 0.0 || distance <= hlod.distance;
        let content = content_namespace(world, &scene_path);
        let share = content.map_or(0, |_| crossing_share(range, hlod.fade, distance));
        let want = within && share < 16;
        match (want, grid.hlods.remove(&cell)) {
            (false, Some(HlodState::Shown(entities))) => {
                for entity in entities {
                    crate::game::despawn_entity(world, entity);
                }
                grid.stats.hlods_hidden += 1;
            }
            (false, _) => {}
            (true, None) if in_flight >= room => {}
            (true, None) => {
                in_flight += 1;
                let file = root.join(&hlod_path);
                if let Some(preloads) = world.resource_mut::<AssetPreloads>() {
                    preloads.request(&hlod_path);
                }
                let read = ackee_vfs::spawn_blocking(move || {
                    SceneFile::load(&file).map_err(|e| e.to_string())
                });
                grid.hlods.insert(cell, HlodState::Loading(read));
            }
            (true, Some(HlodState::Loading(mut read))) => match read.try_take() {
                Some(Ok(scene)) => {
                    grid.hlods.insert(cell, HlodState::Loaded(Box::new(scene)));
                }
                Some(Err(error)) => {
                    ackee_core::log::warn!(%error, %hlod_path, "an HLOD could not be read");
                    grid.hlods.insert(cell, HlodState::Loaded(Box::default()));
                }
                None => {
                    grid.hlods.insert(cell, HlodState::Loading(read));
                }
            },
            (true, Some(HlodState::Loaded(scene))) => {
                let decoding = world
                    .resource::<AssetPreloads>()
                    .and_then(|p| p.state(&hlod_path))
                    == Some(PreloadState::Loading);
                if decoding {
                    grid.hlods.insert(cell, HlodState::Loaded(scene));
                } else {
                    let entities = spawn_hlod(world, &scene, &root, cell);
                    grid.stats.hlods_shown += 1;
                    grid.hlods.insert(cell, HlodState::Shown(entities));
                }
            }
            (true, Some(shown)) => {
                grid.hlods.insert(cell, shown);
            }
        }
        // The crossing: the cell's content and its HLOD share the dither while both are drawn.
        let shown = matches!(grid.hlods.get(&cell), Some(HlodState::Shown(_)));
        let drawn = match (content, shown) {
            (Some(_), true) => share,
            _ => 16,
        };
        if grid.fades.get(&cell).copied().unwrap_or(16) != drawn {
            let (content_look, hlod_look) = crossing_appearances(drawn);
            if let Some(namespace) = content {
                fade_content(world, namespace, drawn, content_look);
            }
            if let Some(HlodState::Shown(entities)) = grid.hlods.get(&cell) {
                for &entity in entities {
                    let _ = world.insert(entity, hlod_look);
                }
            }
            if drawn == 16 {
                grid.fades.remove(&cell);
            } else {
                grid.fades.insert(cell, drawn);
            }
        }
    }
}

/// The namespace a cell's added scene is in, once its entities have arrived.
fn content_namespace(world: &World, path: &str) -> Option<u64> {
    world
        .resource::<AddedScenes>()?
        .scenes
        .iter()
        .find(|s| s.path == path && s.loaded)
        .map(|s| s.namespace)
}

/// Gives a cell's root entities the crossing's appearance, keeping the one each had so a
/// finished crossing gives it back.
fn fade_content(world: &mut World, namespace: u64, share: u32, look: Appearance) {
    let roots: Vec<Entity> = crate::added_scenes::entities_of(world, namespace)
        .into_iter()
        .filter(|&e| {
            ackee_scene::hierarchy::parent(world, e).is_none_or(|p| {
                world
                    .get::<SceneId>(p)
                    .is_none_or(|id| namespace_of(id.0) != namespace)
            })
        })
        .collect();
    for entity in roots {
        if share >= 16 {
            if let Some(FadeSaved(saved)) = world.remove::<FadeSaved>(entity) {
                match saved {
                    Some(appearance) => {
                        let _ = world.insert(entity, appearance);
                    }
                    None => {
                        world.remove::<Appearance>(entity);
                    }
                }
            }
            continue;
        }
        let own = match world.get::<FadeSaved>(entity) {
            Some(saved) => saved.0,
            None => {
                let own = world.get::<Appearance>(entity).copied();
                let _ = world.insert(entity, FadeSaved(own));
                own
            }
        };
        let tint = own.map_or(Appearance::PLAIN.tint, |a| a.tint);
        let opacity = own.map_or(1.0, |a| a.opacity) * look.opacity;
        let _ = world.insert(
            entity,
            Appearance {
                tint,
                opacity: (opacity * 16.0).round() / 16.0,
                dither: look.dither,
            },
        );
    }
}

/// Spawns an HLOD scene's entities: drawn like any other, but not the scene's (never saved,
/// no id, never sent).
fn spawn_hlod(world: &mut World, scene: &SceneFile, root: &Path, cell: CellCoord) -> Vec<Entity> {
    let Ok(scene) = scene.resolve_prefabs(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for desc in &scene.entities {
        let entity = world.spawn();
        let mut desc = desc.clone();
        desc.id = None;
        crate::game::attach_entity_tree(world, entity, &desc, root);
        let _ = world.remove::<ackee_scene::SceneEntity>(entity);
        let _ = world.insert(entity, Hlod(cell));
        out.push(entity);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crossing_shares_every_cell_of_the_dither_once() {
        for share in 0..=16 {
            let (content, hlod) = crossing_appearances(share);
            // The renderer's test (appearance.wgsl `coverage_keeps`): a cell k of the 4x4
            // ordered dither is kept when fract((k + 0.5) / 16 + offset / 16) < opacity.
            for k in 0..16u32 {
                let keeps = |a: &Appearance| {
                    let turned = (((k as f32 + 0.5) / 16.0) + a.dither as f32 / 16.0).fract();
                    a.opacity >= 1.0 || turned < a.opacity
                };
                assert!(
                    keeps(&content) != keeps(&hlod),
                    "share {share}, cell {k}: exactly one of the two draws it"
                );
            }
        }
        assert_eq!(crossing_share(100.0, 20.0, 100.0), 0);
        assert_eq!(crossing_share(100.0, 20.0, 90.0), 8);
        assert_eq!(crossing_share(100.0, 20.0, 10.0), 16);
    }
}
