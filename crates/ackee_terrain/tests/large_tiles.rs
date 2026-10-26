//! Phase 55b: larger terrain tiles. A terrain stored in tiles of 512 or 1024 cells is, once
//! loaded, exactly the terrain of 256-cell tiles it is cut into: the same pages, the same
//! heights everywhere, streamed page by page from a quarter (or a sixteenth) of the files. And a
//! terrain the floating origin has moved thousands of kilometres off still answers heights to
//! the millimetre, where `f32` arithmetic on its corner would not.

use std::path::PathBuf;

use ackee_core::math::Vec3;
use ackee_terrain::{
    StreamingRequest, StreamingSettings, TerrainAsset, TerrainLayer, TerrainLayout, TerrainQuery,
    TerrainStreamer, TileSource, local_xz, tile_path,
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-large-tiles-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One function of the whole grid's vertex, so every tiling of it agrees on every edge.
fn ground(x: u32, z: u32) -> u16 {
    let (x, z) = (f64::from(x), f64::from(z));
    (30_000.0 + 12_000.0 * (x * 0.013).sin() * (z * 0.009).cos() + 40.0 * x - 25.0 * z) as u16
}

/// The same 1024 × 1024 cells as 4 × 4 tiles of 256 and as tiles of `cells`, painted, holed
/// and treed alike, saved; both loaded back.
fn twins(name: &str, cells: u32) -> (PathBuf, TerrainAsset, PathBuf, TerrainAsset) {
    let dir = scratch(name);
    let mut small = TerrainAsset::from_heights(
        (4, 4),
        vec![TerrainLayer::new("ground"), TerrainLayer::new("rock")],
        ground,
    );
    for (x, z) in small.manifest.tile_coords() {
        let tile = small.tile_mut(x, z);
        tile.set_hole(3 + x, 7 + z, true);
        tile.set_density(10, 10, (x * 40 + z) as u8);
        tile.set_splat(128, 128, [100, 155, 0, 0, 0, 0, 0, 0]);
        tile.set_trees(vec![ackee_terrain::TreeInstance {
            column: 40.0 + x as f32,
            row: 200.0 - z as f32,
            yaw: 0.25 * x as f32,
            scale: 1.0 + 0.1 * z as f32,
            layer: 0,
        }]);
    }
    small.update_hashes();
    let mut large = small.clone();
    large.manifest = large.manifest.clone().with_tile_cells(cells);
    large.update_hashes();
    let small_path = dir.join("small.terrain.ron");
    let large_path = dir.join("large.terrain.ron");
    small.save(&small_path).unwrap();
    let report = large.save(&large_path).unwrap();
    let k = (cells / 256) as usize;
    assert_eq!(report.written.len(), 16 / (k * k), "one file a stored tile");
    let small = TerrainAsset::load(&small_path).unwrap();
    let large = TerrainAsset::load(&large_path).unwrap();
    (small_path, small, large_path, large)
}

#[test]
fn a_terrain_of_large_tiles_is_the_terrain_of_its_pages() {
    for cells in [512, 1024] {
        let (_, small, large_path, large) = twins(&format!("pages{cells}"), cells);
        assert_eq!(large.manifest.tiles, (4, 4), "counted in pages once loaded");
        assert_eq!(large.manifest.tile_cells, cells);
        let stored = large.manifest.stored_coords();
        assert_eq!(stored.len(), (1024 / cells).pow(2) as usize);
        for (x, z) in &stored {
            let bytes = std::fs::read(tile_path(&large_path, *x, *z)).unwrap();
            assert_eq!(
                &bytes[12..16],
                &(cells + 1).to_le_bytes(),
                "{cells} cells a side"
            );
        }
        assert!(!tile_path(&large_path, 3, 3).is_file() || cells == 256);
        // Every page is the small terrain's tile, holes, splat, density and trees.
        for (x, z) in small.manifest.tile_coords() {
            assert_eq!(
                large.tile(x, z),
                small.tile(x, z),
                "page ({x}, {z}) of {cells}"
            );
        }
        large.check_seams().unwrap();
        // So every height and normal is the same, bit for bit, wherever it is asked.
        let layout = TerrainLayout {
            tiles: (4, 4),
            world_size: 1000.0,
            height_scale: 300.0,
        };
        let (a, b) = (
            TerrainQuery::new(layout, &small),
            TerrainQuery::new(layout, &large),
        );
        for i in 0..400 {
            let x = -499.0 + (i % 20) as f32 * 49.9 + (i / 20) as f32 * 0.37;
            let z = -499.0 + (i / 20) as f32 * 49.9 + (i % 7) as f32 * 0.11;
            assert_eq!(
                a.height_and_normal_at(x, z),
                b.height_and_normal_at(x, z),
                "({x}, {z})"
            );
            assert_eq!(a.layer_weights_at(x, z), b.layer_weights_at(x, z));
        }
        // Saved unchanged, nothing is written; one page edited, its stored tile is.
        let mut edited = large.clone();
        assert!(edited.save(&large_path).unwrap().written.is_empty());
        edited.tile_mut(3, 2).set_density(1, 1, 7);
        let k = cells / 256;
        assert_eq!(edited.save(&large_path).unwrap().written, [(3 / k, 2 / k)]);
        assert_eq!(TerrainAsset::load(&large_path).unwrap(), edited);
    }
}

#[test]
fn a_large_tile_terrain_streams_page_by_page_from_its_files() {
    let (small_path, small, large_path, large) = twins("streaming", 512);
    let layout = TerrainLayout {
        tiles: (4, 4),
        world_size: 1000.0,
        height_scale: 300.0,
    };
    let settings = StreamingSettings {
        tile_budget: 16,
        max_pending_reads: 4,
    };
    let mut a = TerrainStreamer::new(&small_path, small.manifest.clone(), layout, settings);
    let mut b = TerrainStreamer::new(&large_path, large.manifest.clone(), layout, settings);
    let request = [StreamingRequest {
        position: Vec3::new(-300.0, 0.0, -300.0),
        reach: 2000.0,
        required: 10.0,
    }];
    for streamer in [&mut a, &mut b] {
        for _ in 0..8 {
            streamer.update(&request);
            streamer.finish_pending();
        }
    }
    assert_eq!(a.loaded_tiles(), b.loaded_tiles());
    assert_eq!(a.loaded_tiles().len(), 16);
    for (x, z) in a.loaded_tiles() {
        assert_eq!(TileSource::tile(&a, x, z), TileSource::tile(&b, x, z));
    }
    // Four files for sixteen pages.
    assert_eq!(a.reads_started(), 16);
    assert!(b.reads_started() <= 4, "{}", b.reads_started());
}

/// Phase 55b: precision relative to the floating origin. A 2,000 km terrain of 250.3 m tiles
/// has been moved by the floating origin so that tile (8000, 8000), 977 km from its centre, is
/// under the camera, near `(0, 0, 0)`. Taken in `f64`, a point there finds the ground exactly
/// where it is; the `f32` subtraction it used to be is off by centimetres.
#[test]
fn a_far_terrain_answers_heights_to_the_millimetre() {
    let tile = ackee_terrain::TileData::default();
    struct One(ackee_terrain::TileData);
    impl TileSource for One {
        fn tiles(&self) -> (u32, u32) {
            (8192, 8192)
        }
        fn tile(&self, x: u32, z: u32) -> Option<&ackee_terrain::TileData> {
            ((x, z) == (8000, 8000)).then_some(&self.0)
        }
    }
    let mut sloped = tile.clone();
    for r in 0..257 {
        for c in 0..257 {
            sloped.set_height(c, r, (c * 200 + r * 50) as u16);
        }
    }
    let source = One(sloped);
    let layout = TerrainLayout {
        tiles: (8192, 8192),
        world_size: 8192.0 * 250.3,
        height_scale: 1000.0,
    };
    assert!(layout.is_large());
    let query = TerrainQuery::new(layout, &source);
    // Where the corner of tile (8000, 8000) is, in the terrain's own space, in f64.
    let corner = layout.tile_min_f64(8000, 8000);
    // The floating origin moved the terrain so that corner is half a metre from the origin.
    let origin = Vec3::new(-(corner[0] as f32) - 0.5, 0.0, -(corner[1] as f32) - 0.5);
    let mut worst_f64 = 0.0f64;
    let mut worst_f32 = 0.0f64;
    for i in 0..50 {
        let (x, z) = (3.0 + i as f32 * 4.9, 7.0 + i as f32 * 3.1);
        // The exact place in the terrain's space.
        let exact = (
            f64::from(x) - f64::from(origin.x),
            f64::from(z) - f64::from(origin.z),
        );
        let expected = query.height_at_local(exact.0, exact.1).unwrap();
        let (lx, lz) = local_xz(x, z, origin);
        assert_eq!((lx, lz), exact, "taken in f64 this far out");
        let got = query.height_at_local(lx, lz).unwrap();
        worst_f64 = worst_f64.max(f64::from((got - expected).abs()));
        // What it was: the point less the translation in f32.
        let naive = query.height_at(x - origin.x, z - origin.z).unwrap();
        worst_f32 = worst_f32.max(f64::from((naive - expected).abs()));
    }
    assert!(worst_f64 < 1e-3, "{worst_f64}");
    assert!(
        worst_f32 > 1e-2,
        "the f32 path this far out is off by {worst_f32} m"
    );
    // Within PRECISE_BEYOND nothing changes: the f32 subtraction, as it always was.
    let near = Vec3::new(120.25, 0.0, -33.5);
    assert_eq!(
        local_xz(10.1, -7.3, near),
        (f64::from(10.1f32 - 120.25), f64::from(-7.3f32 + 33.5))
    );
    // And a tile's centre in the world is the f64 one, rounded once.
    let centre = layout.tile_center_in(origin, 8000, 8000);
    let exact = f64::from(origin.x) + corner[0] + f64::from(layout.tile_size()) / 2.0;
    assert!(
        (f64::from(centre.x) - exact).abs() < 1e-3,
        "{} vs {exact}",
        centre.x
    );
}
