use std::path::{Path, PathBuf};

use ackee_terrain::{
    CELL_RESOLUTION, TerrainAsset, TerrainError, TerrainLayer, TerrainLayout, TerrainManifest,
    TerrainQuery, TileData, TileSource, VERTEX_RESOLUTION, tile_path,
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-terrain-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn layers() -> Vec<TerrainLayer> {
    vec![
        TerrainLayer::new("grass"),
        TerrainLayer::new("sand"),
        TerrainLayer::new("rock"),
    ]
}

/// A small deterministic generator, so the tests need no dependencies.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[test]
fn saves_and_loads_with_hashes() {
    let dir = scratch("save");
    let path = dir.join("island.terrain.ron");
    let mut terrain = TerrainAsset::from_heights((3, 2), layers(), |x, z| (x * 7 + z * 3) as u16);
    terrain.tile_mut(1, 1).set_hole(4, 5, true);
    terrain.tile_mut(2, 0).set_density(0, 0, 90);

    let report = terrain.save(&path).unwrap();
    assert_eq!(report.written.len(), 6);
    assert!(report.manifest_written);
    assert!(dir.join("island_tiles/2_1.tile").is_file());
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text, terrain.manifest.to_ron());

    let loaded = TerrainAsset::load(&path).unwrap();
    assert_eq!(loaded, terrain);
    assert!(loaded.tile(1, 1).is_hole(4, 5));
    for (x, z) in loaded.manifest.tile_coords() {
        let bytes = std::fs::read(tile_path(&path, x, z)).unwrap();
        assert_eq!(
            ackee_vfs::content_hash(&bytes),
            loaded.manifest.hashes[loaded.manifest.tile_index(x, z)]
        );
    }
    loaded.check_seams().unwrap();

    // Saving again writes nothing; changing one tile writes that tile and the manifest.
    let before = std::fs::metadata(tile_path(&path, 0, 0))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(terrain.save(&path).unwrap(), Default::default());
    terrain.tile_mut(2, 1).set_hole(0, 0, true);
    let report = terrain.save(&path).unwrap();
    assert_eq!(report.written, [(2, 1)]);
    assert!(report.manifest_written);
    assert_eq!(
        std::fs::metadata(tile_path(&path, 0, 0))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
    assert_eq!(TerrainAsset::load(&path).unwrap(), terrain);

    // A deleted tile file is written again even though its hash is unchanged.
    std::fs::remove_file(tile_path(&path, 1, 0)).unwrap();
    assert_eq!(terrain.save(&path).unwrap().written, [(1, 0)]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loading_refuses_changed_and_missing_tiles() {
    let dir = scratch("broken");
    let path = dir.join("hills.terrain.ron");
    let mut terrain = TerrainAsset::new((2, 1), layers());
    terrain.save(&path).unwrap();

    let mut other = TileData::flat(5).encode();
    std::fs::write(tile_path(&path, 1, 0), &other).unwrap();
    let error = TerrainAsset::load(&path).unwrap_err();
    assert!(matches!(error, TerrainError::Invalid { .. }));
    assert!(error.to_string().contains("1_0.tile"), "{error}");
    assert!(
        error.to_string().contains("save the terrain again"),
        "{error}"
    );

    other.truncate(100);
    let hash = ackee_vfs::content_hash(&other);
    let error = ackee_terrain::decode_tile(Path::new("x.tile"), hash, &other).unwrap_err();
    assert!(error.to_string().contains("truncated"), "{error}");

    std::fs::remove_file(tile_path(&path, 1, 0)).unwrap();
    let error = TerrainAsset::load(&path).unwrap_err();
    assert!(matches!(error, TerrainError::Io { .. }), "{error}");

    std::fs::write(
        &path,
        "(version: 1, tiles: (2, 1), layers: [(name: \"a\")], hashes: [])",
    )
    .unwrap();
    let error = TerrainAsset::load(&path).unwrap_err();
    assert!(error.to_string().contains("2 × 1 tiles need 2"), "{error}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn seams_must_match() {
    let mut terrain = TerrainAsset::from_heights((2, 2), layers(), |x, z| (x ^ z) as u16);
    terrain.check_seams().unwrap();
    terrain.tile_mut(1, 1).set_height(0, 3, 9999);
    assert_eq!(
        terrain.check_seams().unwrap_err(),
        "tiles (0, 1) and (1, 1) differ along their shared edge at vertex 3"
    );
    let mut terrain = TerrainAsset::new((1, 2), layers());
    terrain
        .tile_mut(0, 0)
        .set_splat(7, VERTEX_RESOLUTION - 1, [0, 255, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        terrain.check_seams().unwrap_err(),
        "tiles (0, 0) and (0, 1) differ along their shared edge at vertex 7"
    );
}

#[test]
fn layout_places_tiles_around_the_entity() {
    let layout = TerrainLayout {
        tiles: (4, 2),
        world_size: 1000.0,
        height_scale: 200.0,
    };
    assert_eq!(layout.tile_size(), 250.0);
    assert_eq!(layout.extent(), [1000.0, 500.0]);
    assert_eq!(layout.cell_size(), 250.0 / 256.0);
    assert_eq!(layout.tile_min(0, 0), [-500.0, -250.0]);
    assert_eq!(layout.tile_center(3, 1), [375.0, 125.0]);
    assert_eq!(layout.height(u16::MAX), 200.0);
    assert_eq!(layout.height(0), 0.0);
    assert_eq!(layout.tile_at(-500.0, -250.0), Some((0, 0)));
    assert_eq!(layout.tile_at(-250.0, 0.0), Some((1, 1)));
    assert_eq!(layout.tile_at(500.0, 250.0), Some((3, 1)));
    assert_eq!(layout.tile_at(500.1, 0.0), None);
    assert_eq!(layout.tile_at(0.0, -250.1), None);
}

#[test]
fn heights_follow_the_physics_triangulation() {
    // One cell per meter: 256 m per tile.
    let layout = TerrainLayout {
        tiles: (1, 1),
        world_size: CELL_RESOLUTION as f32,
        height_scale: 65535.0 / 100.0,
    };
    let mut terrain = TerrainAsset::new((1, 1), layers());
    // Cell (0, 0) at the (−X, −Z) corner: the +X and +Z corners are raised by 1 m.
    let tile = terrain.tile_mut(0, 0);
    tile.set_height(1, 0, 100);
    tile.set_height(0, 1, 100);
    let query = TerrainQuery::new(layout, &terrain);
    let corner = -128.0;
    let at = |u: f32, v: f32| query.height_at(corner + u, corner + v).unwrap();
    let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
    assert!(close(at(0.0, 0.0), 0.0));
    assert!(close(at(1.0, 0.0), 1.0));
    assert!(close(at(0.0, 1.0), 1.0));
    // The diagonal runs from the +Z corner to the +X corner, so its midpoint is 1 m high
    // (bilinear filtering would give 0.5 m) and points off it are planar within a triangle.
    assert!(close(at(0.5, 0.5), 1.0));
    assert!(close(at(0.25, 0.25), 0.5));
    assert!(close(at(0.75, 0.75), 0.5));
    assert!(close(at(0.9, 0.3), 0.8));

    let normal = query.normal_at(corner + 0.2, corner + 0.2).unwrap();
    let expected = ackee_core::math::Vec3::new(-1.0, 1.0, -1.0).normalize();
    assert!(normal.abs_diff_eq(expected, 1e-5), "{normal}");
    let normal = query.normal_at(corner + 0.8, corner + 0.8).unwrap();
    let expected = ackee_core::math::Vec3::new(1.0, 1.0, 1.0).normalize();
    assert!(normal.abs_diff_eq(expected, 1e-5), "{normal}");
}

#[test]
fn heights_of_a_slope_are_exact_across_tiles() {
    // Heights rise 1 sample per vertex along X and 2 along Z, across a 3 × 2 grid of tiles.
    let terrain = TerrainAsset::from_heights((3, 2), layers(), |x, z| (x + 2 * z) as u16);
    let layout = TerrainLayout {
        tiles: (3, 2),
        world_size: 600.0,
        height_scale: 400.0,
    };
    let query = TerrainQuery::new(layout, &terrain);
    let [width, depth] = layout.extent();
    let per_sample = 400.0 / 65535.0;
    let cell = f64::from(layout.cell_size());
    let mut rng = Rng(7);
    for _ in 0..10_000 {
        let x = (rng.next() - 0.5) * width;
        let z = (rng.next() - 0.5) * depth;
        let gx = (f64::from(x) + f64::from(width) / 2.0) / cell;
        let gz = (f64::from(z) + f64::from(depth) / 2.0) / cell;
        let expected = (gx + 2.0 * gz) * per_sample;
        let height = query.height_at(x, z).unwrap();
        assert!(
            (f64::from(height) - expected).abs() < 1e-3,
            "{x}, {z}: {height} against {expected}"
        );
        let normal = query.normal_at(x, z).unwrap();
        let slope = per_sample / cell;
        let expected =
            ackee_core::math::Vec3::new(-slope as f32, 1.0, (-2.0 * slope) as f32).normalize();
        assert!(
            normal.abs_diff_eq(expected, 1e-4),
            "{normal} against {expected}"
        );
    }
    assert_eq!(query.height_at(-width, 0.0), None);
    assert_eq!(query.normal_at(0.0, depth), None);
}

#[test]
fn holes_and_unloaded_tiles_have_no_ground() {
    let mut terrain = TerrainAsset::new((2, 1), layers());
    terrain.tile_mut(0, 0).set_hole(10, 20, true);
    let layout = TerrainLayout {
        tiles: (2, 1),
        world_size: 512.0,
        height_scale: 10.0,
    };
    // One meter cells; tile (0, 0) spans x -256..0, z -128..128.
    let query = TerrainQuery::new(layout, &terrain);
    assert_eq!(query.height_at(-256.0 + 10.5, -128.0 + 20.5), None);
    assert_eq!(query.layer_at(-256.0 + 10.5, -128.0 + 20.5), None);
    assert_eq!(query.height_at(-256.0 + 11.5, -128.0 + 20.5), Some(0.0));

    struct OnlyFirst<'a>(&'a TerrainAsset);
    impl TileSource for OnlyFirst<'_> {
        fn tiles(&self) -> (u32, u32) {
            self.0.manifest.tiles
        }
        fn tile(&self, x: u32, z: u32) -> Option<&TileData> {
            (x == 0 && z == 0).then(|| self.0.tile(0, 0))
        }
    }
    let partial = OnlyFirst(&terrain);
    let query = TerrainQuery::new(layout, &partial);
    assert_eq!(query.height_at(-1.0, 0.0), Some(0.0));
    assert_eq!(query.height_at(1.0, 0.0), None);
}

/// The surface grid reads both at once from one lookup of the cell; what it reads has to be
/// what the two calls answer, to the bit, on rough ground, off it and over a hole.
#[test]
fn height_and_normal_at_is_the_two_calls() {
    let mut terrain = TerrainAsset::from_heights((2, 2), layers(), |x, z| {
        ((x * 7919 + z * 104_729) % 4093 * 13) as u16
    });
    terrain.tile_mut(1, 0).set_hole(40, 50, true);
    let layout = TerrainLayout {
        tiles: (2, 2),
        world_size: 300.0,
        height_scale: 250.0,
    };
    let query = TerrainQuery::new(layout, &terrain);
    let [width, depth] = layout.extent();
    let mut rng = Rng(11);
    let (mut on, mut off) = (0, 0);
    for _ in 0..20_000 {
        let x = (rng.next() - 0.5) * width * 1.1;
        let z = (rng.next() - 0.5) * depth * 1.1;
        let both = query.height_and_normal_at(x, z);
        match (query.height_at(x, z), query.normal_at(x, z)) {
            (Some(height), Some(normal)) => {
                let (h, n) = both.expect("ground under both calls");
                assert_eq!(h.to_bits(), height.to_bits(), "{x}, {z}");
                assert_eq!(
                    n.to_array().map(f32::to_bits),
                    normal.to_array().map(f32::to_bits)
                );
                on += 1;
            }
            (None, None) => {
                assert_eq!(both, None, "{x}, {z}");
                off += 1;
            }
            other => panic!("{x}, {z}: the two calls disagree, {other:?}"),
        }
    }
    assert!(
        on > 15_000 && off > 1_000,
        "{on} on the ground, {off} off it"
    );
}

#[test]
fn layers_blend_between_vertices() {
    let mut terrain = TerrainAsset::new((1, 1), layers());
    let tile = terrain.tile_mut(0, 0);
    // Column 1 is sand, column 2 rock and sand, the rest grass.
    for row in 0..VERTEX_RESOLUTION {
        tile.set_splat(1, row, [0, 255, 0, 0, 0, 0, 0, 0]);
        tile.set_splat(2, row, [0, 100, 200, 0, 0, 0, 0, 0]);
        tile.set_splat(3, row, [0; 8]);
    }
    let layout = TerrainLayout {
        tiles: (1, 1),
        world_size: 256.0,
        height_scale: 1.0,
    };
    let query = TerrainQuery::new(layout, &terrain);
    let x = |column: f32| -128.0 + column;
    assert_eq!(query.layer_at(x(0.2), 0.0), Some(0));
    assert_eq!(query.layer_at(x(0.8), 0.0), Some(1));
    assert_eq!(query.layer_at(x(1.4), 0.0), Some(1));
    assert_eq!(query.layer_at(x(1.9), 0.0), Some(2));
    let weights = query.layer_weights_at(x(1.5), 0.0).unwrap();
    let total = 255.0 * 0.5 + 300.0 * 0.5;
    assert!((weights[1] - (255.0 * 0.5 + 50.0) / total).abs() < 1e-5);
    assert!((weights[2] - 100.0 / total).abs() < 1e-5);
    assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    // Unpainted corners count as nothing; fully unpainted ground is the first layer.
    assert_eq!(query.layer_at(x(2.9), 5.0), Some(2));
    let mut blank = TerrainAsset::new((1, 1), layers());
    for row in 0..VERTEX_RESOLUTION {
        for column in 0..VERTEX_RESOLUTION {
            blank.tile_mut(0, 0).set_splat(column, row, [0; 8]);
        }
    }
    let query = TerrainQuery::new(layout, &blank);
    assert_eq!(
        query.layer_weights_at(0.0, 0.0),
        Some([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
    );
}

#[test]
fn manifests_name_layers_and_hash_the_terrain() {
    let a = TerrainAsset::from_heights((2, 2), layers(), |x, _| x as u16);
    let mut b = a.clone();
    assert_eq!(a.manifest.content_hash(), b.manifest.content_hash());
    b.tile_mut(1, 1).set_density(3, 3, 1);
    b.update_hashes();
    assert_ne!(a.manifest.content_hash(), b.manifest.content_hash());
    assert_eq!(a.manifest.layer_index("rock"), Some(2));
    let parsed = TerrainManifest::parse(&a.manifest.to_ron(), Path::new("a.terrain.ron")).unwrap();
    assert_eq!(parsed, a.manifest);
}
