//! Streaming tiles around sources: nearest first, within the budget, required tiles at once,
//! least recently needed tiles evicted, and broken tiles skipped. The terrain is served from
//! memory through a mounted VFS source, so a 4 km terrain costs one tile's bytes.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ackee_core::math::Vec3;
use ackee_terrain::{
    StreamingRequest, StreamingSettings, TILE_MEMORY, TerrainLayer, TerrainLayout, TerrainManifest,
    TerrainStreamer, TileData,
};

/// Every tile of a terrain, the same flat tile, except `broken` ones.
#[derive(Debug)]
struct MemoryTerrain {
    tile: Vec<u8>,
    broken: Option<String>,
    reads: AtomicUsize,
}

impl ackee_vfs::Source for MemoryTerrain {
    fn contains(&self, name: &str) -> bool {
        name.starts_with("big_tiles/")
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.broken.as_deref() == Some(name) {
            return Ok(b"not a tile".to_vec());
        }
        Ok(self.tile.clone())
    }
}

struct Fixture {
    root: PathBuf,
    source: Arc<MemoryTerrain>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        ackee_vfs::unmount(&self.root);
    }
}

/// A 16 × 2 terrain of 250 m tiles (4 km along X) mounted from memory.
fn big_terrain(
    name: &str,
    broken: Option<&str>,
    settings: StreamingSettings,
) -> (Fixture, TerrainStreamer) {
    let root = std::env::temp_dir().join(format!("ackee-streaming-{name}-{}", std::process::id()));
    let tile = TileData::flat(1000).encode();
    let mut manifest = TerrainManifest::new((16, 2), vec![TerrainLayer::new("ground")]);
    manifest.hashes = vec![ackee_vfs::content_hash(&tile); 32];
    let source = Arc::new(MemoryTerrain {
        tile,
        broken: broken.map(str::to_owned),
        reads: AtomicUsize::new(0),
    });
    #[derive(Debug)]
    struct Shared(Arc<MemoryTerrain>);
    impl ackee_vfs::Source for Shared {
        fn contains(&self, name: &str) -> bool {
            self.0.contains(name)
        }
        fn read(&self, name: &str) -> io::Result<Vec<u8>> {
            self.0.read(name)
        }
    }
    ackee_vfs::mount_source(&root, Shared(Arc::clone(&source)));
    let layout = TerrainLayout {
        tiles: (16, 2),
        world_size: 4000.0,
        height_scale: 100.0,
    };
    let streamer = TerrainStreamer::new(&root.join("big.terrain.ron"), manifest, layout, settings);
    (Fixture { root, source }, streamer)
}

fn tile_under(position: Vec3) -> (u32, u32) {
    (
        ((position.x + 2000.0) / 250.0).floor().clamp(0.0, 15.0) as u32,
        ((position.z + 250.0) / 250.0).floor().clamp(0.0, 1.0) as u32,
    )
}

/// Done-when groundwork: flying 4 km across the terrain, the loaded tiles never exceed the
/// budget and the tile under the flyer is always loaded.
#[test]
fn a_4_km_flight_stays_within_the_budget_with_ground_underneath() {
    let settings = StreamingSettings {
        tile_budget: 12,
        max_pending_reads: 4,
    };
    let (fixture, mut streamer) = big_terrain("flight", None, settings);
    let mut most = 0;
    let mut evicted = 0;
    for step in 0..=400 {
        let position = Vec3::new(-1990.0 + step as f32 * 9.95, 50.0, 60.0);
        let update = streamer.update(&[StreamingRequest {
            position,
            reach: 400.0,
            required: 80.0,
        }]);
        evicted += update.evicted.len();
        let (x, z) = tile_under(position);
        assert!(
            streamer.is_loaded(x, z),
            "no ground under {position} at step {step}"
        );
        let loaded = streamer.loaded_tiles().len();
        assert!(
            loaded <= settings.tile_budget,
            "{loaded} tiles at step {step}"
        );
        assert!(streamer.memory() <= settings.tile_budget * TILE_MEMORY);
        assert!(streamer.pending_reads() <= settings.max_pending_reads);
        most = most.max(loaded);
    }
    assert!(most > 6, "tiles ahead stream in: at most {most}");
    assert!(evicted > 10, "tiles behind are evicted: {evicted}");
    // Each tile is read once per stay: 32 tiles, a few read again after eviction.
    streamer.finish_pending();
    let reads = fixture.source.reads.load(Ordering::SeqCst) as u64;
    assert_eq!(reads, streamer.reads_started());
    assert!(reads < 64, "{reads} reads");
}

#[test]
fn background_reads_start_nearest_first_and_required_tiles_load_at_once() {
    let settings = StreamingSettings {
        tile_budget: 8,
        max_pending_reads: 1,
    };
    let (_fixture, mut streamer) = big_terrain("order", None, settings);
    // In tile (3, 0), nearer its +X edge: tile (4, 0) is the nearest other tile.
    let position = Vec3::new(-1030.0, 0.0, -100.0);
    let update = streamer.update(&[StreamingRequest {
        position,
        reach: 600.0,
        required: 0.0,
    }]);
    assert!(update.loaded.is_empty(), "nothing is required");
    assert_eq!(streamer.pending_reads(), 1);
    let finished = streamer.finish_pending();
    assert_eq!(
        finished.loaded,
        [(3, 0)],
        "the tile under the request first"
    );
    streamer.update(&[StreamingRequest {
        position,
        reach: 600.0,
        required: 0.0,
    }]);
    assert_eq!(
        streamer.finish_pending().loaded,
        [(4, 0)],
        "then the nearest other tile (30 m away)"
    );

    // A required tile far away loads before the update returns.
    let far = Vec3::new(1800.0, 0.0, 100.0);
    let update = streamer.update(&[StreamingRequest {
        position: far,
        reach: 0.0,
        required: 10.0,
    }]);
    assert!(update.loaded.contains(&(15, 1)), "{update:?}");
    assert!(streamer.is_loaded(15, 1));
}

#[test]
fn least_recently_needed_tiles_are_evicted_first() {
    let settings = StreamingSettings {
        tile_budget: 3,
        max_pending_reads: 1,
    };
    let (_fixture, mut streamer) = big_terrain("evict", None, settings);
    let at = |x: u32| StreamingRequest {
        position: Vec3::new(-2000.0 + 250.0 * x as f32 + 125.0, 0.0, -125.0),
        reach: 0.0,
        required: 0.0,
    };
    // Visit tiles 0, 1, 2 (row 0), then 1 again, then 5: tile 0 was needed longest ago.
    for x in [0, 1, 2, 1] {
        streamer.update(&[at(x)]);
        streamer.finish_pending();
        streamer.update(&[at(x)]);
    }
    assert_eq!(streamer.loaded_tiles(), [(0, 0), (1, 0), (2, 0)]);
    streamer.update(&[at(5)]);
    streamer.finish_pending();
    let update = streamer.update(&[at(5)]);
    assert_eq!(update.evicted, [(0, 0)]);
    assert_eq!(streamer.loaded_tiles(), [(1, 0), (2, 0), (5, 0)]);
    // A tile in reach is never evicted, even over the budget.
    let update = streamer.update(&[
        StreamingRequest {
            required: 10.0,
            ..at(1)
        },
        StreamingRequest {
            required: 10.0,
            ..at(2)
        },
        StreamingRequest {
            required: 10.0,
            ..at(5)
        },
        StreamingRequest {
            required: 10.0,
            ..at(9)
        },
    ]);
    assert!(update.evicted.is_empty());
    assert_eq!(streamer.loaded_tiles().len(), 4);
}

#[test]
fn broken_tiles_are_skipped_and_not_retried() {
    let (fixture, mut streamer) = big_terrain(
        "broken",
        Some("big_tiles/0_0.tile"),
        StreamingSettings::default(),
    );
    let request = StreamingRequest {
        position: Vec3::new(-1900.0, 0.0, -100.0),
        reach: 0.0,
        required: 1.0,
    };
    let update = streamer.update(&[request]);
    assert!(update.loaded.is_empty());
    assert!(!streamer.is_loaded(0, 0));
    streamer.update(&[request]);
    assert_eq!(fixture.source.reads.load(Ordering::SeqCst), 1);
}

#[test]
fn overridden_tiles_load_from_memory_even_after_eviction() {
    let (fixture, mut streamer) = big_terrain(
        "overrides",
        Some("big_tiles/0_0.tile"),
        StreamingSettings {
            tile_budget: 1,
            max_pending_reads: 4,
        },
    );
    let mut edited = TileData::flat(1000);
    edited.set_height(5, 5, 9000);
    let edited = Arc::new(edited);
    // Tile (0, 0) is broken on disk; its override loads instead, without a read.
    assert!(!streamer.set_tile_override(0, 0, Arc::clone(&edited)));
    assert!(streamer.has_tile_override(0, 0));
    let at_first = StreamingRequest {
        position: Vec3::new(-1900.0, 0.0, -100.0),
        reach: 0.0,
        required: 1.0,
    };
    let update = streamer.update(&[at_first]);
    assert_eq!(update.loaded, [(0, 0)]);
    assert_eq!(streamer.tile_data(0, 0).unwrap().height(5, 5), 9000);
    assert_eq!(fixture.source.reads.load(Ordering::SeqCst), 0);

    // Replacing a loaded tile's override changes it at once.
    let mut again = (*edited).clone();
    again.set_height(5, 5, 100);
    assert!(streamer.set_tile_override(0, 0, Arc::new(again)));
    assert_eq!(streamer.tile_data(0, 0).unwrap().height(5, 5), 100);

    // Evicted for a tile far away, then needed again: still the override.
    let far = StreamingRequest {
        position: Vec3::new(1900.0, 0.0, 100.0),
        ..at_first
    };
    let update = streamer.update(&[far]);
    assert_eq!(update.evicted, [(0, 0)]);
    streamer.update(&[at_first]);
    assert_eq!(streamer.tile_data(0, 0).unwrap().height(5, 5), 100);
    assert_eq!(
        fixture.source.reads.load(Ordering::SeqCst),
        1,
        "only the far tile was read"
    );
}

/// A sparse terrain of 4096 × 4096 tiles (Phase 55b), a thousand kilometres across, with three
/// tiles: a request near them loads them, and a request where there are none loads nothing.
#[test]
fn a_sparse_terrain_streams_only_the_tiles_it_has() {
    let root = std::env::temp_dir().join(format!("ackee-streaming-sparse-{}", std::process::id()));
    let tile = TileData::flat(1000).encode();
    let mut manifest = TerrainManifest::sparse(
        (4096, 4096),
        vec![(2048, 2048), (2049, 2048), (2048, 2049)],
        vec![TerrainLayer::new("ground")],
    );
    manifest.hashes = vec![ackee_vfs::content_hash(&tile); 3];
    manifest.validate().unwrap();
    let source = Arc::new(MemoryTerrain {
        tile,
        broken: None,
        reads: AtomicUsize::new(0),
    });
    #[derive(Debug)]
    struct Shared(Arc<MemoryTerrain>);
    impl ackee_vfs::Source for Shared {
        fn contains(&self, name: &str) -> bool {
            self.0.contains(name)
        }
        fn read(&self, name: &str) -> io::Result<Vec<u8>> {
            self.0.read(name)
        }
    }
    ackee_vfs::mount_source(&root, Shared(Arc::clone(&source)));
    let _fixture = Fixture {
        root: root.clone(),
        source: Arc::clone(&source),
    };
    let layout = TerrainLayout {
        tiles: (4096, 4096),
        world_size: 4096.0 * 250.0,
        height_scale: 100.0,
    };
    let mut streamer = TerrainStreamer::new(
        &root.join("big.terrain.ron"),
        manifest,
        layout,
        StreamingSettings {
            tile_budget: 16,
            max_pending_reads: 4,
        },
    );
    // The centre of the grid is the terrain's origin; tile (2048, 2048) starts there.
    let near = StreamingRequest {
        position: Vec3::new(250.0, 0.0, 250.0),
        reach: 600.0,
        required: 600.0,
    };
    let update = streamer.update(&[near]);
    let mut loaded = update.loaded.clone();
    loaded.sort_unstable();
    assert_eq!(loaded, [(2048, 2048), (2048, 2049), (2049, 2048)]);
    // Far out on the empty part of the grid, nothing is there to load.
    let empty = StreamingRequest {
        position: Vec3::new(-300_000.0, 0.0, 200_000.0),
        reach: 2000.0,
        required: 2000.0,
    };
    let reads = source.reads.load(Ordering::SeqCst);
    let update = streamer.update(&[empty]);
    assert!(update.loaded.is_empty());
    assert_eq!(
        source.reads.load(Ordering::SeqCst),
        reads,
        "no read of an absent tile"
    );
}
