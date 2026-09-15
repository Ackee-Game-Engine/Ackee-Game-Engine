//! Terrain in a game: a scene's terrain entity gets its component, gameplay reads it by name,
//! saves keep it, cooking packs the manifest and tiles with matching content hashes, and a
//! renderer draws it with its layers' colours.
//!
//! The drawing test skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

mod support;

use ackee_engine::cook::{CookKind, CookOptions, cook, cook_to_file};
use ackee_engine::game::{capture_scene, clear_scene, load_scene_file};
use ackee_engine::prelude::*;
use ackee_engine::render::{RenderError, TerrainRenderer};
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

/// A camera above a terrain looking down, and the sun.
const VIEW: &str = r#"(
    entities: [
        (
            transform: (translation: (0.0, 60.0, 0.001), look_at: Some((0.0, 0.0, 0.0))),
            camera: Some((clear_color: (1.0, 0.0, 0.0, 1.0))),
        ),
        (directional_light: Some(())),
        (
            name: Some("Meadow"),
            terrain: Some((asset: "terrain/meadow.terrain.ron", world_size: 256.0, height_scale: 20.0)),
        ),
    ],
)"#;

#[test]
fn terrain_scenes_draw_their_terrain_with_layer_colours() {
    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let dir = support::scratch("terrain", "draw");
    let level = dir.join("view.ron");
    std::fs::write(&level, VIEW).unwrap();
    let mut meadow = TerrainAsset::from_heights(
        (2, 2),
        vec![TerrainLayer::new("grass").with_albedo([0.05, 0.5, 0.05])],
        |x, z| ((x + z) % 64) as u16 * 100,
    );
    meadow
        .save(&dir.join("terrain/meadow.terrain.ron"))
        .unwrap();

    let mut world = World::new();
    world.insert_resource(renderer);
    let entities = load_scene_file(&mut world, &level).unwrap();
    let handle = world
        .get::<TerrainRenderer>(entities[2])
        .expect("a renderer is present, so the terrain is drawn")
        .terrain;
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    assert_eq!(
        renderer.terrain(handle).map(|t| t.tile_count()),
        Some(4),
        "every tile is uploaded"
    );
    renderer.render_world(&world).unwrap();
    assert!(renderer.stats().terrain_nodes > 0);
    let pixel = renderer.read_pixels().unwrap().pixel(32, 32);
    assert!(
        pixel[1] > pixel[0] + 40 && pixel[1] > pixel[2] + 40,
        "the grass layer's green: {pixel:?}"
    );
    world.insert_resource(renderer);

    // Clearing the scene frees the terrain's GPU state.
    clear_scene(&mut world);
    assert!(
        world
            .resource::<Renderer>()
            .unwrap()
            .terrain(handle)
            .is_none()
    );

    // A terrain that doesn't load is logged; the rest of the scene still loads.
    std::fs::remove_dir_all(dir.join("terrain")).unwrap();
    let entities = load_scene_file(&mut world, &level).unwrap();
    assert!(world.get::<TerrainRenderer>(entities[2]).is_none());
    assert!(world.get::<Terrain>(entities[2]).is_some());
}
