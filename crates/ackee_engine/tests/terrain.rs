//! Terrain in a game: a scene's terrain entity gets its component, gameplay reads it by name,
//! saves keep it, and cooking packs the manifest and tiles with matching content hashes.

mod support;

use ackee_engine::cook::{CookKind, CookOptions, cook, cook_to_file};
use ackee_engine::game::{capture_scene, load_scene_file};
use ackee_engine::prelude::*;
use ackee_engine::terrain::{Terrain, TerrainAsset, TerrainLayer, tile_path};
use ackee_reflect::PropertyValue;

const LEVEL: &str = r#"(
    entities: [
        (
            name: Some("Island"),
            transform: (translation: (0.0, -2.0, 0.0)),
            terrain: Some((asset: "terrain/island.terrain.ron", world_size: 500.0, height_scale: 80.0)),
        ),
    ],
)"#;

fn island_terrain() -> TerrainAsset {
    let mut terrain = TerrainAsset::from_heights(
        (2, 2),
        vec![TerrainLayer::new("grass"), TerrainLayer::new("sand")],
        |x, z| ((x * 13 + z * 5) % 4096) as u16,
    );
    terrain.tile_mut(1, 0).set_hole(9, 9, true);
    terrain.tile_mut(0, 1).set_density(100, 100, 255);
    terrain
}

#[test]
fn scenes_place_terrains_and_cooking_packs_them() {
    let dir = support::scratch("terrain", "cook");
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();
    let manifest = dir.join("terrain/island.terrain.ron");
    let mut terrain = island_terrain();
    terrain.save(&manifest).unwrap();

    let mut world = World::new();
    let entities = load_scene_file(&mut world, &level).unwrap();
    let island = entities[0];
    assert_eq!(
        world.get::<Terrain>(island),
        Some(&Terrain {
            asset: dir.join("terrain/island.terrain.ron"),
            world_size: 500.0,
            height_scale: 80.0,
        })
    );
    let registry = ackee_engine::engine_components::engine_components();
    assert_eq!(
        registry.get_field(&world, island, "Terrain", "height_scale"),
        Some(PropertyValue::F32(80.0))
    );
    let error = registry
        .set_field(
            &mut world,
            island,
            "Terrain",
            "world_size",
            PropertyValue::F32(1.0),
        )
        .unwrap_err();
    assert!(error.contains("can't be changed at runtime"), "{error}");
    let saved = capture_scene(&world);
    assert_eq!(
        saved.entities[0].terrain.as_ref().map(|t| t.asset.as_str()),
        Some("terrain/island.terrain.ron")
    );

    // The pack holds the manifest and every tile, each entry hashed like the manifest says.
    let options = CookOptions {
        root: dir.clone(),
        scene: Some(level.clone()),
        input: None,
        compress_textures: false,
    };
    let pack_path = dir.join("game.ackpak");
    let report = cook_to_file(&options, &pack_path).unwrap();
    assert_eq!(report.count(CookKind::Terrain), 1);
    assert_eq!(report.count(CookKind::TerrainTile), 4);
    let pack = ackee_vfs::Pack::open(&pack_path).unwrap();
    for (x, z) in terrain.manifest.tile_coords() {
        let entry = pack
            .entry(&format!("terrain/island_tiles/{x}_{z}.tile"))
            .expect("tile packed");
        assert!(entry.is_compressed());
        assert_eq!(
            entry.hash(),
            terrain.manifest.hashes[terrain.manifest.tile_index(x, z)]
        );
    }

    // Mounted where no files exist, the terrain loads from the pack alone.
    let mount = dir.join("mounted");
    ackee_vfs::mount(&mount, pack);
    let packed = TerrainAsset::load(&mount.join("terrain/island.terrain.ron")).unwrap();
    ackee_vfs::unmount(&mount);
    assert_eq!(packed, terrain);

    // A tile edited without saving the manifest, broken seams, a missing tile or a missing
    // terrain fail the cook.
    let tile = tile_path(&manifest, 1, 1);
    let original = std::fs::read(&tile).unwrap();
    let mut other = terrain.tile(1, 1).clone();
    other.set_height(5, 5, 60000);
    std::fs::write(&tile, other.encode()).unwrap();
    let error = cook(&options).unwrap_err();
    assert!(error.contains("1_1.tile"), "{error}");
    assert!(error.contains("save the terrain again"), "{error}");
    std::fs::write(&tile, &original).unwrap();

    terrain.tile_mut(1, 1).set_height(0, 7, 60000);
    terrain.save(&manifest).unwrap();
    let error = cook(&options).unwrap_err();
    assert!(
        error.contains("tiles (0, 1) and (1, 1) differ along their shared edge at vertex 7"),
        "{error}"
    );
    std::fs::write(&tile, &original).unwrap();
    island_terrain().save(&manifest).unwrap();
    cook(&options).unwrap();

    std::fs::write(tile_path(&manifest, 0, 0), b"ACKTTILE").unwrap();
    let error = cook(&options).unwrap_err();
    assert!(error.contains("0_0.tile"), "{error}");
    std::fs::remove_dir_all(dir.join("terrain")).unwrap();
    let error = cook(&options).unwrap_err();
    assert!(
        error.contains("`terrain/island.terrain.ron`, which does not exist"),
        "{error}"
    );
}
