//! Streaming: loading a terrain's tiles around where they are needed.
//!
//! A [`TerrainStreamer`] keeps a terrain's manifest and the tiles near its streaming sources.
//! Each [`update`](TerrainStreamer::update) takes the sources (in the terrain entity's space)
//! and:
//! 1. takes in the tiles whose reads finished;
//! 2. loads, right away, any missing tile a source *requires* (the tiles its colliders need),
//!    so a character never stands where no ground has loaded;
//! 3. starts reading the tiles within each source's *reach*, nearest first, in rings around
//!    the sources, on the VFS workers, a few at a time;
//! 4. evicts the least recently needed tiles once more than the budget are loaded.
//!
//! Tiles in reach are never evicted to make room for others; the reach should fit the budget.
//! Reads beyond the budget wait until a tile out of reach can be evicted.
//!
//! An editor with unsaved changes gives the streamer
//! [overrides](TerrainStreamer::set_tile_override): tiles that load from memory instead of
//! their files (which the manifest's hashes may no longer match).
//!
//! A terrain of larger tiles (Phase 55b) streams in 256-cell pages like any other: a page is
//! read with its stored tile's file, and every page of that file arrives with it (those
//! beyond the budget and out of reach are evicted in the same update).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_vfs::Pending;

use crate::asset::Pages;
use crate::tile::ENCODED_SIZE;
use crate::{TerrainError, TerrainLayout, TerrainManifest, TileData, TileSource};

/// How a terrain streams.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamingSettings {
    /// Tiles loaded at most (each about [`TILE_MEMORY`] bytes).
    pub tile_budget: usize,
    /// Tile reads running at once.
    pub max_pending_reads: usize,
}

impl Default for StreamingSettings {
    fn default() -> Self {
        Self {
            tile_budget: 36,
            max_pending_reads: 4,
        }
    }
}

/// The bytes a loaded tile takes.
pub const TILE_MEMORY: usize = ENCODED_SIZE;

/// Where tiles are needed, in the terrain entity's space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamingRequest {
    pub position: Vec3,
    /// Tiles within this many meters (horizontally) load in the background.
    pub reach: f32,
    /// Tiles within this many meters must be loaded before the update returns (none when 0).
    pub required: f32,
}

/// What an update changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamingUpdate {
    /// Tiles loaded since the last update, nearest a source first.
    pub loaded: Vec<(u32, u32)>,
    /// Tiles evicted in this update.
    pub evicted: Vec<(u32, u32)>,
}

#[derive(Debug)]
struct Loaded {
    data: Arc<TileData>,
    /// The last update that needed the tile.
    used: u64,
}

/// Streams one terrain's tiles.
#[derive(Debug)]
pub struct TerrainStreamer {
    path: PathBuf,
    manifest: TerrainManifest,
    layout: TerrainLayout,
    settings: StreamingSettings,
    loaded: HashMap<(u32, u32), Loaded>,
    /// Reads in progress, by stored tile (which is the tile, for 256-cell tiles).
    pending: HashMap<(u32, u32), Pending<Result<Pages, TerrainError>>>,
    /// Tiles that failed to load (warned once; not retried).
    failed: HashSet<(u32, u32)>,
    /// Tiles that load from memory instead of their files.
    overrides: HashMap<(u32, u32), Arc<TileData>>,
    update: u64,
    reads_started: u64,
    /// Where edits may change it, in its entity's space; anywhere for `None`.
    edit_area: Option<EditArea>,
}

/// The corners of an area with the least X and Z and with the most.
pub type EditArea = ((f64, f64), (f64, f64));

impl TerrainStreamer {
    /// A streamer for the terrain whose manifest is at `path`, placed by `layout` (whose tile
    /// grid must match the manifest's). No tiles load until [`update`](Self::update).
    pub fn new(
        path: &Path,
        manifest: TerrainManifest,
        layout: TerrainLayout,
        settings: StreamingSettings,
    ) -> Self {
        debug_assert_eq!(
            manifest.tiles, layout.tiles,
            "the layout and manifest differ"
        );
        Self {
            path: path.to_owned(),
            manifest,
            layout,
            settings: StreamingSettings {
                tile_budget: settings.tile_budget.max(1),
                max_pending_reads: settings.max_pending_reads.max(1),
            },
            loaded: HashMap::new(),
            pending: HashMap::new(),
            failed: HashSet::new(),
            overrides: HashMap::new(),
            update: 0,
            reads_started: 0,
            edit_area: None,
        }
    }

    /// Keeps the edits that follow ([`crate::edit`]) within an area, or lets them anywhere.
    pub fn set_edit_area(&mut self, area: Option<EditArea>) {
        self.edit_area = area;
    }

    pub fn edit_area(&self) -> Option<EditArea> {
        self.edit_area
    }

    pub fn manifest(&self) -> &TerrainManifest {
        &self.manifest
    }

    pub fn layout(&self) -> &TerrainLayout {
        &self.layout
    }

    pub fn settings(&self) -> StreamingSettings {
        self.settings
    }

    /// The loaded tiles, sorted.
    pub fn loaded_tiles(&self) -> Vec<(u32, u32)> {
        let mut tiles: Vec<(u32, u32)> = self.loaded.keys().copied().collect();
        tiles.sort_unstable();
        tiles
    }

    pub fn is_loaded(&self, x: u32, z: u32) -> bool {
        self.loaded.contains_key(&(x, z))
    }

    /// A loaded tile, shared.
    pub fn tile_data(&self, x: u32, z: u32) -> Option<&Arc<TileData>> {
        self.loaded.get(&(x, z)).map(|tile| &tile.data)
    }

    /// Makes tile `(x, z)` load as `data` from now on instead of from its file (an editor's
    /// unsaved edit). A loaded tile is replaced at once and a read in progress is ignored.
    /// Returns whether the tile was loaded, so callers know to upload it again.
    pub fn set_tile_override(&mut self, x: u32, z: u32, data: Arc<TileData>) -> bool {
        let tile = (x, z);
        self.failed.remove(&tile);
        if self.manifest.pages_per_tile() == 1 {
            self.pending.remove(&tile);
        }
        self.overrides.insert(tile, data.clone());
        match self.loaded.get_mut(&tile) {
            Some(loaded) => {
                loaded.data = data;
                true
            }
            None => false,
        }
    }

    /// Tile `(x, z)` taken out to be changed while the game runs (runtime terraforming): its
    /// override, the loaded tile, or a read of its file now, without a copy where nothing
    /// else holds it. Give it back with [`put_edited`](Self::put_edited), which makes it an
    /// override, so the change outlives the tile's eviction. `None` for a tile the terrain
    /// lacks and one that will not load.
    pub fn take_for_edit(&mut self, x: u32, z: u32) -> Option<TileData> {
        let tile = (x, z);
        if !self.manifest.has_tile(x, z) {
            return None;
        }
        // The loaded tile shares the override: let go of it so the take need not copy.
        if let Some(loaded) = self.loaded.get_mut(&tile) {
            let data = std::mem::replace(&mut loaded.data, placeholder());
            self.overrides.entry(tile).or_insert(data);
        }
        if let Some(data) = self.overrides.remove(&tile) {
            return Some(Arc::unwrap_or_clone(data));
        }
        let (stored, _) = self.manifest.stored_tile_of(x, z);
        self.reads_started += 1;
        match crate::load_stored_tile(&self.path, &self.manifest, stored.0, stored.1) {
            Ok(pages) => pages
                .into_iter()
                .find(|(page, _)| *page == tile)
                .map(|(_, data)| data),
            Err(error) => {
                ackee_core::log::warn!(%error, x, z, "cannot read a terrain tile to change it");
                None
            }
        }
    }

    /// Gives back a tile [`take_for_edit`](Self::take_for_edit) took, changed: it loads from
    /// memory from now on, and is replaced at once where it is loaded.
    pub fn put_edited(&mut self, x: u32, z: u32, data: TileData) {
        self.set_tile_override(x, z, Arc::new(data));
    }

    /// Whether tile `(x, z)` loads from an override.
    pub fn has_tile_override(&self, x: u32, z: u32) -> bool {
        self.overrides.contains_key(&(x, z))
    }

    /// Tile `(x, z)` as the game now has it, loaded or not: what is asked about ground that has
    /// not streamed in must not depend on where the camera is. Reads the tile's file where it
    /// has to.
    pub fn tile_wherever(&self, x: u32, z: u32) -> Option<Arc<TileData>> {
        if let Some(data) = self.tile_data(x, z).or_else(|| self.overrides.get(&(x, z))) {
            return Some(data.clone());
        }
        if !self.manifest.has_tile(x, z) {
            return None;
        }
        crate::asset::load_tile(&self.path, &self.manifest, x, z)
            .map_err(|error| {
                ackee_core::log::warn!(%error, x, z, "cannot read a terrain tile");
            })
            .ok()
            .map(Arc::new)
    }

    /// The tiles that load from memory instead of their files: what the game changed.
    pub fn changed_tiles(&self) -> impl Iterator<Item = ((u32, u32), &Arc<TileData>)> + '_ {
        self.overrides.iter().map(|(tile, data)| (*tile, data))
    }

    /// What the game changed: a patch for each tile that differs from its file
    /// ([`TileData::patch_from`]), by tile.
    pub fn patches(&self) -> Vec<((u32, u32), Vec<u8>)> {
        let mut tiles: Vec<_> = self.overrides.iter().collect();
        tiles.sort_unstable_by_key(|(tile, _)| **tile);
        tiles
            .into_iter()
            .filter_map(|(&(x, z), data)| {
                let file = crate::asset::load_tile(&self.path, &self.manifest, x, z)
                    .map_err(|error| {
                        ackee_core::log::error!(%error, x, z, "cannot save a changed terrain tile");
                    })
                    .ok()?;
                Some(((x, z), data.patch_from(&file)?))
            })
            .collect()
    }

    /// Puts a patch on a tile's file, which the tile loads as from now on.
    pub fn apply_patch(&mut self, x: u32, z: u32, patch: &[u8]) -> Result<(), String> {
        if !self.manifest.has_tile(x, z) {
            return Err(format!("the terrain has no tile ({x}, {z})"));
        }
        let file = crate::asset::load_tile(&self.path, &self.manifest, x, z)
            .map_err(|error| error.to_string())?;
        self.put_edited(x, z, file.with_patch(patch)?);
        Ok(())
    }

    /// Tile file reads in progress.
    pub fn pending_reads(&self) -> usize {
        self.pending.len()
    }

    /// Tile reads started since the streamer was made.
    pub fn reads_started(&self) -> u64 {
        self.reads_started
    }

    /// The bytes the loaded tiles take.
    pub fn memory(&self) -> usize {
        self.loaded.len() * TILE_MEMORY
    }

    /// Advances streaming for these requests. Blocks only to load tiles a request requires.
    pub fn update(&mut self, requests: &[StreamingRequest]) -> StreamingUpdate {
        self.update_ahead(requests, &[])
    }

    /// [`update`](Self::update), with requests for where the sources are about to be, each with
    /// the metres until they are. Those tiles load in the background after the nearer ones.
    pub fn update_ahead(
        &mut self,
        requests: &[StreamingRequest],
        ahead: &[(StreamingRequest, f32)],
    ) -> StreamingUpdate {
        self.update += 1;
        let mut update = StreamingUpdate::default();
        self.finish_reads(&mut update);

        // Every tile in reach, with its distance to the nearest request. Only the tiles near a
        // request are visited, and only those the terrain has (a sparse one lacks most).
        let mut distances: HashMap<(u32, u32), f32> = HashMap::new();
        let mut required = HashSet::new();
        for (request, later) in (requests.iter().map(|r| (r, 0.0)))
            .chain(ahead.iter().map(|(r, later)| (r, later.max(0.0))))
        {
            let reach = request.reach.max(request.required).max(0.0);
            for (x, z) in tiles_near(&self.layout, request.position, reach) {
                if !self.manifest.has_tile(x, z) {
                    continue;
                }
                let distance = tile_distance(&self.layout, x, z, request.position);
                if distance <= reach {
                    let nearest = distances.entry((x, z)).or_insert(f32::INFINITY);
                    *nearest = nearest.min(distance + later);
                }
                if request.required > 0.0 && distance <= request.required {
                    required.insert((x, z));
                }
            }
        }
        let mut wanted: Vec<(f32, (u32, u32))> = distances
            .into_iter()
            .map(|(tile, distance)| (distance, tile))
            .collect();
        // Nearest first; ties in row order, so the order is the same everywhere.
        wanted.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.1.cmp(&b.1.1))
                .then(a.1.0.cmp(&b.1.0))
        });
        for (_, tile) in &wanted {
            if let Some(loaded) = self.loaded.get_mut(tile) {
                loaded.used = self.update;
            }
        }
        let in_reach: HashSet<(u32, u32)> = wanted.iter().map(|(_, tile)| *tile).collect();

        // Required tiles load now, nearest first.
        for (_, tile) in &wanted {
            if !required.contains(tile)
                || self.loaded.contains_key(tile)
                || self.failed.contains(tile)
            {
                continue;
            }
            if let Some(data) = self.overrides.get(tile).cloned() {
                self.take_shared(*tile, data, &mut update);
                continue;
            }
            let (stored, _) = self.manifest.stored_tile_of(tile.0, tile.1);
            let result = match self.pending.remove(&stored) {
                Some(pending) => wait(pending),
                None => {
                    self.reads_started += 1;
                    crate::load_stored_tile(&self.path, &self.manifest, stored.0, stored.1)
                }
            };
            self.take(stored, result, &mut update);
        }

        // Background reads, nearest first, while there is room.
        for (_, tile) in &wanted {
            if self.pending.len() >= self.settings.max_pending_reads {
                break;
            }
            let (stored, _) = self.manifest.stored_tile_of(tile.0, tile.1);
            if self.loaded.contains_key(tile)
                || self.pending.contains_key(&stored)
                || self.failed.contains(tile)
            {
                continue;
            }
            let room = self.loaded.len() + self.pending.len() < self.settings.tile_budget
                || self.loaded.keys().any(|loaded| !in_reach.contains(loaded));
            if !room {
                break;
            }
            // Overrides need no read.
            if let Some(data) = self.overrides.get(tile).cloned() {
                self.take_shared(*tile, data, &mut update);
                continue;
            }
            let (path, hash) = (
                crate::tile_path(&self.path, stored.0, stored.1),
                self.manifest.stored_hash(stored.0, stored.1).unwrap_or(0),
            );
            self.reads_started += 1;
            let cells = self.manifest.tile_cells;
            let pages = self.manifest.pages_of(stored.0, stored.1);
            let read = ackee_vfs::spawn_blocking(move || {
                let bytes = ackee_vfs::read(&path).map_err(|source| TerrainError::Io {
                    path: path.clone(),
                    source,
                })?;
                crate::decode_stored_tile(&path, cells, pages, hash, &bytes)
            });
            self.pending.insert(stored, read);
        }
        self.evict(&in_reach, &mut update);
        update
    }

    /// Blocks until every read in progress finishes (for tools, tests and loading screens).
    pub fn finish_pending(&mut self) -> StreamingUpdate {
        let mut update = StreamingUpdate::default();
        let mut tiles: Vec<(u32, u32)> = self.pending.keys().copied().collect();
        tiles.sort_unstable();
        for tile in tiles {
            if let Some(pending) = self.pending.remove(&tile) {
                let result = wait(pending);
                self.take(tile, result, &mut update);
            }
        }
        update
    }

    fn finish_reads(&mut self, update: &mut StreamingUpdate) {
        let mut done: Vec<((u32, u32), Result<Pages, TerrainError>)> = Vec::new();
        for (tile, pending) in &mut self.pending {
            if let Some(result) = pending.try_take() {
                done.push((*tile, result));
            }
        }
        done.sort_unstable_by_key(|(tile, _)| (tile.1, tile.0));
        for (tile, result) in done {
            self.pending.remove(&tile);
            self.take(tile, result, update);
        }
    }

    /// Takes in what a read of stored tile `stored` gave: every page of it not loaded yet.
    fn take(
        &mut self,
        stored: (u32, u32),
        result: Result<Pages, TerrainError>,
        update: &mut StreamingUpdate,
    ) {
        match result {
            Ok(pages) => {
                for (tile, data) in pages {
                    if self.loaded.contains_key(&tile) || !self.manifest.has_tile(tile.0, tile.1) {
                        continue;
                    }
                    // An override set while the read ran wins.
                    let data = self
                        .overrides
                        .get(&tile)
                        .cloned()
                        .unwrap_or_else(|| Arc::new(data));
                    self.take_shared(tile, data, update);
                }
            }
            Err(error) => {
                ackee_core::log::warn!(%error, x = stored.0, z = stored.1, "cannot stream a terrain tile");
                for tile in self.manifest.pages_of(stored.0, stored.1) {
                    if let Some(data) = self.overrides.get(&tile).cloned() {
                        if !self.loaded.contains_key(&tile) {
                            self.take_shared(tile, data, update);
                        }
                    } else {
                        self.failed.insert(tile);
                    }
                }
            }
        }
    }

    fn take_shared(&mut self, tile: (u32, u32), data: Arc<TileData>, update: &mut StreamingUpdate) {
        self.loaded.insert(
            tile,
            Loaded {
                data,
                used: self.update,
            },
        );
        update.loaded.push(tile);
    }

    /// Evicts tiles out of reach, least recently needed first, until the budget holds.
    fn evict(&mut self, in_reach: &HashSet<(u32, u32)>, update: &mut StreamingUpdate) {
        while self.loaded.len() > self.settings.tile_budget {
            let Some(tile) = self
                .loaded
                .iter()
                .filter(|(tile, _)| !in_reach.contains(tile))
                .min_by_key(|(tile, loaded)| (loaded.used, tile.1, tile.0))
                .map(|(tile, _)| *tile)
            else {
                break;
            };
            self.loaded.remove(&tile);
            update.evicted.push(tile);
        }
    }
}

/// What a loaded tile holds for the moment its data is out being changed: one shared flat
/// tile, made once, so taking a tile never allocates one.
fn placeholder() -> Arc<TileData> {
    static PLACEHOLDER: std::sync::OnceLock<Arc<TileData>> = std::sync::OnceLock::new();
    PLACEHOLDER
        .get_or_init(|| Arc::new(TileData::flat(0)))
        .clone()
}

/// Waits for a read. On wasm32 reads finish on the calling thread, so they're already done.
fn wait(pending: Pending<Result<Pages, TerrainError>>) -> Result<Pages, TerrainError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        pending.wait()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut pending = pending;
        pending
            .try_take()
            .expect("reads finish before spawn_blocking returns on wasm32")
    }
}

/// A terrain entity's streamer: scene terrains get one when they spawn, and gameplay queries
/// (scripting API 1.8) answer from its loaded tiles.
#[derive(Debug)]
pub struct TerrainStream(pub TerrainStreamer);

impl ackee_ecs::Component for TerrainStream {}

impl TileSource for TerrainStreamer {
    fn tiles(&self) -> (u32, u32) {
        self.layout.tiles
    }

    fn tile(&self, x: u32, z: u32) -> Option<&TileData> {
        self.loaded.get(&(x, z)).map(|tile| &*tile.data)
    }
}

/// The tiles whose squares might come within `reach` of `position` (a superset).
fn tiles_near(
    layout: &TerrainLayout,
    position: Vec3,
    reach: f32,
) -> impl Iterator<Item = (u32, u32)> + use<> {
    let size = layout.tile_size();
    let [min_x, min_z] = layout.tile_min(0, 0);
    let (width, depth) = layout.tiles;
    let range = |at: f32, min: f32, tiles: u32| {
        let first = ((at - reach - min) / size).floor();
        let last = ((at + reach - min) / size).floor();
        if last < 0.0 || first >= tiles as f32 || !first.is_finite() || !last.is_finite() {
            0..0
        } else {
            first.max(0.0) as u32..(last as u32).min(tiles - 1) + 1
        }
    };
    let columns = range(position.x, min_x, width);
    let rows = range(position.z, min_z, depth);
    rows.flat_map(move |z| columns.clone().map(move |x| (x, z)))
}

/// The horizontal distance from `position` to tile `(x, z)`'s square (0 inside it).
pub fn tile_distance(layout: &TerrainLayout, x: u32, z: u32, position: Vec3) -> f32 {
    let [tile_x, tile_z] = layout.tile_min(x, z);
    let size = layout.tile_size();
    let dx = (tile_x - position.x)
        .max(position.x - (tile_x + size))
        .max(0.0);
    let dz = (tile_z - position.z)
        .max(position.z - (tile_z + size))
        .max(0.0);
    (dx * dx + dz * dz).sqrt()
}
