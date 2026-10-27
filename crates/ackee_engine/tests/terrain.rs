//! Terrain in a game: a scene's terrain entity gets its component, gameplay reads it by name,
//! saves keep it, cooking packs the manifest, tiles and layer textures (checking their sizes),
//! a renderer draws it with its layers' textures, physics gives tiles near streaming sources
//! colliders, and the network handshake compares the terrain both machines loaded.
//!
//! The drawing test skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

mod support;

use support::named;

use ackee_engine::cook::{CookKind, CookOptions, cook, cook_to_file};
use ackee_engine::game::{capture_scene, clear_scene, load_scene_file};
use ackee_engine::prelude::*;
use ackee_engine::render::{RenderError, TerrainRenderer};
use ackee_engine::terrain::{Terrain, TerrainAsset, TerrainLayer, TextureKind, tile_path};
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
            layer: "default".into(),
            friction: 0.7,
            layer_friction: Vec::new(),
            load_radius: 500.0,
            tile_budget: 36,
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
        cache: None,
        ..Default::default()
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
    // A white texture tinted green, and a normal map that doesn't load.
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    png(&dir.join("textures/grass.png"), 16, [255, 255, 255, 255]);
    let mut meadow = TerrainAsset::from_heights(
        (2, 2),
        vec![
            TerrainLayer::new("grass")
                .with_albedo([0.05, 0.5, 0.05])
                .with_textures(
                    Some("textures/grass.png"),
                    Some("textures/missing.png"),
                    None,
                ),
        ],
        |x, z| ((x + z) % 64) as u16 * 100,
    );
    meadow
        .save(&dir.join("terrain/meadow.terrain.ron"))
        .unwrap();

    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let entities = load_scene_file(&mut world, &level).unwrap();
    let handle = world
        .get::<TerrainRenderer>(entities[2])
        .expect("a renderer is present, so the terrain is drawn")
        .terrain;
    // Tiles stream in around the camera, two uploads a frame.
    let uploaded = |world: &World| {
        world
            .resource::<Renderer>()
            .unwrap()
            .terrain(handle)
            .map(|t| t.tile_count())
    };
    assert_eq!(uploaded(&world), Some(0));
    // The camera's colliders need all four tiles, so they load at once; two upload a frame.
    ackee_engine::terrain_streaming::stream_terrain(&mut world);
    assert_eq!(uploaded(&world), Some(2));
    ackee_engine::terrain_streaming::stream_terrain(&mut world);
    assert_eq!(uploaded(&world), Some(4), "every tile is uploaded");
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    assert!(renderer.stats().terrain_nodes > 0);
    let (width, _, _, _) = renderer
        .terrain(handle)
        .unwrap()
        .layer_array(TextureKind::Albedo);
    assert_eq!(width, 16, "the albedo texture is uploaded");
    let pixel = renderer.read_pixels().unwrap().pixel(32, 32);
    assert!(
        pixel[1] > pixel[0] + 40 && pixel[1] > pixel[2] + 40,
        "the grass layer's green: {pixel:?}"
    );
    ackee_engine::render::insert_renderer(&mut world, renderer);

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

fn png(path: &std::path::Path, size: u32, texel: [u8; 4]) {
    image::RgbaImage::from_pixel(size, size, image::Rgba(texel))
        .save(path)
        .unwrap();
}

#[test]
fn terrain_layer_textures_cook_compressed_and_must_share_a_size() {
    let dir = support::scratch("terrain", "textures");
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();
    png(&dir.join("textures/grass.png"), 64, [60, 160, 50, 255]);
    png(
        &dir.join("textures/grass_normal.png"),
        64,
        [128, 128, 255, 255],
    );
    png(&dir.join("textures/sand.png"), 128, [200, 180, 120, 255]);
    png(&dir.join("textures/odd.png"), 48, [0, 0, 0, 255]);
    let manifest = dir.join("terrain/island.terrain.ron");
    let mut terrain = island_terrain();
    terrain.manifest.layers[0] = TerrainLayer::new("grass").with_textures(
        Some("textures/grass.png"),
        Some("textures/grass_normal.png"),
        None,
    );
    terrain.manifest.layers[1] =
        TerrainLayer::new("sand").with_textures(Some("textures/sand.png"), None, None);
    terrain.save(&manifest).unwrap();

    let options = CookOptions {
        root: dir.clone(),
        scene: Some(level.clone()),
        input: None,
        compress_textures: true,
        cache: None,
        ..Default::default()
    };
    let pack_path = dir.join("game.ackpak");
    let report = cook_to_file(&options, &pack_path).unwrap();
    assert_eq!(report.count(CookKind::Texture), 4);
    let pack = ackee_vfs::Pack::open(&pack_path).unwrap();
    for (name, encoding) in [
        ("textures/grass.png", ackee_asset::TextureEncoding::Bc7),
        (
            "textures/grass_normal.png",
            ackee_asset::TextureEncoding::Bc5,
        ),
        ("textures/sand.png", ackee_asset::TextureEncoding::Bc7),
    ] {
        let bytes = pack.read(name).unwrap().unwrap();
        let texture = ackee_asset::decode_texture(std::path::Path::new(name), &bytes).unwrap();
        match texture {
            ackee_asset::TextureData::Cooked(cooked) => {
                assert_eq!(cooked.encoding, encoding, "{name}")
            }
            ackee_asset::TextureData::Streamed(streamed) => {
                assert_eq!(streamed.encoding, encoding, "{name}")
            }
            other => panic!("`{name}` is not cooked: {other:?}"),
        }
    }

    // A texture of another size (not a power-of-two multiple) or a missing one fails the cook.
    terrain.manifest.layers[1].albedo_texture = Some("textures/odd.png".into());
    terrain.save(&manifest).unwrap();
    let error = cook(&options).unwrap_err();
    assert!(
        error.contains(
            "layer `sand`'s albedo texture `textures/odd.png` is 48 × 48, but the terrain's albedo textures are 64 × 64"
        ),
        "{error}"
    );
    terrain.manifest.layers[1].albedo_texture = Some("textures/gone.png".into());
    terrain.save(&manifest).unwrap();
    let error = cook(&options).unwrap_err();
    assert!(
        error.contains("uses `textures/gone.png`, which does not exist"),
        "{error}"
    );
}

const FIELD: &str = r#"(
    entities: [
        (
            name: Some("Field"),
            terrain: Some((asset: "terrain/field.terrain.ron", world_size: 256.0, height_scale: 20.0)),
        ),
        (
            name: Some("Walker"),
            transform: (translation: (-96.0, 10.0, -96.0)),
            streaming_source: Some((collider_radius: 10.0)),
        ),
        (
            name: Some("Ball"),
            transform: (translation: (96.0, 8.0, 96.0)),
            rigid_body: Some(()),
            collider: Some((shape: Ball(radius: 0.5))),
        ),
    ],
)"#;

/// Tiles near streaming sources (and under dynamic bodies) get colliders in a headless game,
/// lose them once out of reach (past the hysteresis), and go with their terrain.
#[test]
fn terrain_colliders_follow_streaming_sources() {
    use ackee_engine::Simulation;
    use ackee_engine::game::{GameAssets, GamePlugin, despawn_entity};
    use ackee_engine::physics::Physics;

    let dir = support::scratch("terrain", "colliders");
    let level = dir.join("field.ron");
    std::fs::write(&level, FIELD).unwrap();
    // 4 × 4 tiles of 64 m, flat at 5 m.
    TerrainAsset::from_heights((4, 4), vec![TerrainLayer::new("grass")], |_, _| 16384)
        .save(&dir.join("terrain/field.terrain.ron"))
        .unwrap();
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: level,
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut game = app.into_simulation().unwrap();
    game.step().unwrap();
    let field = named(game.world(), "Field");
    let walker = named(game.world(), "Walker");
    let tiles = |game: &Simulation| {
        game.world()
            .resource::<Physics>()
            .unwrap()
            .terrain_tiles(field)
    };
    // The walker's own tile (its reach ends 22 m short of the next) and the ball's.
    assert_eq!(tiles(&game), [(0, 0), (3, 3)]);

    for _ in 0..120 {
        game.step().unwrap();
    }
    let ball = named(game.world(), "Ball");
    let height = game.world().get::<Transform>(ball).unwrap().translation.y;
    let ground = 16384.0 / 65535.0 * 20.0;
    assert!(
        (height - (ground + 0.5)).abs() < 0.05,
        "the ball rests at {height}"
    );
    let hit = game
        .world()
        .resource::<Physics>()
        .unwrap()
        .raycast(Vec3::new(-96.0, 10.0, -96.0), Vec3::NEG_Y, 20.0, None)
        .unwrap();
    assert_eq!(hit.entity, field);
    assert!((hit.point.y - ground).abs() < 0.01);

    let walk_to = |game: &mut Simulation, x: f32| {
        game.world_mut()
            .get_mut::<Transform>(walker)
            .unwrap()
            .translation
            .x = x;
        game.step().unwrap();
    };
    // 34 m past tile (0, 0): beyond its reach and the hysteresis.
    walk_to(&mut game, -30.0);
    assert_eq!(tiles(&game), [(1, 0), (3, 3)]);
    // 4 m from tile (0, 0) again: both.
    walk_to(&mut game, -60.0);
    assert_eq!(tiles(&game), [(0, 0), (1, 0), (3, 3)]);
    // 11 m from tile (1, 0): out of reach, but within the hysteresis.
    walk_to(&mut game, -75.0);
    assert_eq!(tiles(&game), [(0, 0), (1, 0), (3, 3)]);

    despawn_entity(game.world_mut(), field);
    game.step().unwrap();
    assert!(
        game.world()
            .resource::<Physics>()
            .unwrap()
            .terrain_entities()
            .is_empty()
    );
}

const STRIP: &str = r#"(
    entities: [
        (
            name: Some("Strip"),
            terrain: Some((asset: "terrain/strip.terrain.ron", world_size: 800.0, height_scale: 20.0, tile_budget: 4)),
        ),
        (
            name: Some("Runner"),
            transform: (translation: (-395.0, 6.0, 0.0)),
            character_controller: Some(()),
            collider: Some((shape: Capsule(half_height: 0.5, radius: 0.3))),
        ),
    ],
)"#;

/// A headless game streams only what physics needs: a character crossing an 8-tile strip in
/// big steps always has a collider under it, and the loaded tiles stay within the budget.
#[test]
fn streamed_terrain_keeps_ground_under_a_moving_character() {
    use ackee_engine::game::{GameAssets, GamePlugin};
    use ackee_engine::physics::Physics;
    use ackee_engine::terrain_streaming::TerrainStream;

    let dir = support::scratch("terrain", "streaming");
    let level = dir.join("strip.ron");
    std::fs::write(&level, STRIP).unwrap();
    // 8 × 1 tiles of 100 m, flat at 5 m.
    TerrainAsset::from_heights((8, 1), vec![TerrainLayer::new("grass")], |_, _| 16384)
        .save(&dir.join("terrain/strip.terrain.ron"))
        .unwrap();
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: level,
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut game = app.into_simulation().unwrap();
    let strip = named(game.world(), "Strip");
    let runner = named(game.world(), "Runner");
    let mut most = 0;
    let mut evicted_any = false;
    for frame in 0..100 {
        let x = -395.0 + frame as f32 * 7.9;
        game.world_mut()
            .get_mut::<Transform>(runner)
            .unwrap()
            .translation = Vec3::new(x, 6.0, 0.0);
        game.step().unwrap();
        let world = game.world();
        let stream = &world.get::<TerrainStream>(strip).unwrap().0;
        let loaded = stream.loaded_tiles();
        assert!(loaded.len() <= 4, "{} tiles at frame {frame}", loaded.len());
        most = most.max(loaded.len());
        evicted_any |= !loaded.contains(&(0, 0));
        // No camera: nothing ahead loads beyond what colliders need (80 m and the 16 m
        // hysteresis). Tiles behind stay until the budget needs their room.
        assert!(
            loaded
                .iter()
                .all(|&(tx, _)| -400.0 + 100.0 * tx as f32 - x <= 96.0),
            "{loaded:?} at x = {x}"
        );
        let position = world.get::<Transform>(runner).unwrap().translation;
        let hit = world.resource::<Physics>().unwrap().raycast(
            position + Vec3::Y,
            Vec3::NEG_Y,
            30.0,
            Some(runner),
        );
        assert_eq!(
            hit.map(|hit| hit.entity),
            Some(strip),
            "ground under the runner at x = {x} (frame {frame})"
        );
    }
    assert!(
        most >= 2 && evicted_any,
        "most {most}, evicted {evicted_any}"
    );
}

/// A 64 m terrain with grass over one quarter and two painted trees, and the files they use.
fn wooded_terrain(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("foliage")).unwrap();
    std::fs::copy(
        support::root().join("samples/demo_assets/models/cube.gltf"),
        dir.join("foliage/cube.gltf"),
    )
    .unwrap();
    std::fs::write(
        dir.join("foliage/grass.foliage.ron"),
        r#"(version: 1, lods: [(mesh: "foliage/cube.gltf", distance: 40.0)], density: 2.0, scale: (0.2, 0.3), cull_distance: 40.0, wind: (strength: 0.1))"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("foliage/tree.foliage.ron"),
        r#"(version: 1, lods: [(mesh: "foliage/cube.gltf", distance: 200.0)], cull_distance: 200.0, shadows: true, collider: Some((radius: 0.5, height: 6.0)))"#,
    )
    .unwrap();
    let mut terrain =
        TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 16384);
    terrain.manifest.grass = vec![ackee_engine::terrain::GrassLayer {
        foliage: "foliage/grass.foliage.ron".into(),
        layer: None,
    }];
    terrain.manifest.trees = vec!["foliage/tree.foliage.ron".into()];
    let tile = terrain.tile_mut(0, 0);
    for row in 0..128 {
        for column in 0..128 {
            tile.set_density(column, row, 255);
        }
    }
    // Trees at (-16, -16) m and (16, 16) m from the terrain's center.
    tile.set_trees(vec![
        ackee_engine::terrain::TreeInstance {
            column: 64.0,
            row: 64.0,
            yaw: 0.0,
            scale: 1.0,
            layer: 0,
        },
        ackee_engine::terrain::TreeInstance {
            column: 192.0,
            row: 192.0,
            yaw: 0.5,
            scale: 2.0,
            layer: 0,
        },
    ]);
    terrain
        .save(&dir.join("terrain/woods.terrain.ron"))
        .unwrap();
}

const WOODS: &str = r#"(
    entities: [
        (
            name: Some("Woods"),
            terrain: Some((asset: "terrain/woods.terrain.ron", world_size: 64.0, height_scale: 20.0)),
        ),
        (
            name: Some("Walker"),
            transform: (translation: (-10.0, 6.0, -16.0)),
            character_controller: Some(()),
            collider: Some((shape: Capsule(half_height: 0.5, radius: 0.3))),
        ),
    ],
)"#;

/// Painted trees collide in a headless game: capsules stand on the tile, scaled with the tree,
/// and ray hits report the terrain. Cooking checks the foliage files the manifest names.
#[test]
fn painted_trees_collide_and_foliage_files_cook() {
    use ackee_engine::game::{GameAssets, GamePlugin};
    use ackee_engine::physics::Physics;

    let dir = support::scratch("terrain", "trees");
    wooded_terrain(&dir);
    let level = dir.join("woods.ron");
    std::fs::write(&level, WOODS).unwrap();
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: level.clone(),
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut game = app.into_simulation().unwrap();
    game.step().unwrap();
    game.step().unwrap();
    let woods = named(game.world(), "Woods");
    let walker = named(game.world(), "Walker");
    let physics = game.world().resource::<Physics>().unwrap();
    assert!(physics.has_terrain_trees(woods, (0, 0)));
    let ground = 16384.0 / 65535.0 * 20.0;
    // Toward the first tree (radius 0.5 at x = -16) from the walker, at chest height.
    let hit = physics
        .raycast(
            Vec3::new(-10.0, ground + 1.5, -16.0),
            Vec3::NEG_X,
            20.0,
            Some(walker),
        )
        .expect("the first tree");
    assert_eq!(hit.entity, woods);
    assert!((hit.point.x - -15.5).abs() < 0.01, "{}", hit.point.x);
    // The second tree is twice as big: 1 m radius, 12 m tall.
    let hit = physics
        .raycast(Vec3::new(10.0, ground + 11.0, 16.0), Vec3::X, 20.0, None)
        .expect("the tall tree");
    assert!((hit.point.x - 15.0).abs() < 0.01, "{}", hit.point.x);
    assert!(
        physics
            .raycast(Vec3::new(10.0, ground + 12.5, 16.0), Vec3::X, 20.0, None)
            .is_none(),
        "above the tall tree"
    );

    let options = CookOptions {
        root: dir.clone(),
        scene: Some(level),
        input: None,
        compress_textures: false,
        cache: None,
        ..Default::default()
    };
    let report = cook_to_file(&options, &dir.join("woods.ackpak")).unwrap();
    assert_eq!(report.count(CookKind::Foliage), 2);
    std::fs::write(
        dir.join("foliage/tree.foliage.ron"),
        r#"(version: 1, lods: [(mesh: "foliage/gone.gltf", distance: 20.0)])"#,
    )
    .unwrap();
    let error = cook(&options).unwrap_err();
    assert!(
        error.contains("uses `foliage/gone.gltf`, which does not exist"),
        "{error}"
    );
    std::fs::remove_file(dir.join("foliage/tree.foliage.ron")).unwrap();
    let error = cook(&options).unwrap_err();
    assert!(
        error.contains("uses `foliage/tree.foliage.ron`, which does not exist"),
        "{error}"
    );
}

/// With a renderer, grass and trees grow around the camera in patches (a few a frame), draw,
/// and go with the terrain.
#[test]
fn foliage_grows_around_the_camera_and_draws() {
    use ackee_engine::render::FoliageRenderer;
    use ackee_engine::terrain_foliage::{MAX_PATCHES_PER_FRAME, update_terrain_foliage};
    use ackee_engine::terrain_streaming::stream_terrain;

    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let dir = support::scratch("terrain", "foliage");
    wooded_terrain(&dir);
    let level = dir.join("view.ron");
    std::fs::write(
        &level,
        r#"(entities: [
            (transform: (translation: (-16.0, 30.0, -15.99), look_at: Some((-16.0, 0.0, -16.0))), camera: Some(())),
            (directional_light: Some(())),
            (name: Some("Woods"), terrain: Some((asset: "terrain/woods.terrain.ron", world_size: 64.0, height_scale: 20.0))),
        ])"#,
    )
    .unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, &level).unwrap();
    let woods = named(&world, "Woods");
    let foliage = world.get::<FoliageRenderer>(woods).unwrap().foliage;
    let patches = |world: &World| {
        world
            .resource::<Renderer>()
            .unwrap()
            .foliage(foliage)
            .map(|set| (set.patch_count(), set.instance_count()))
            .unwrap()
    };
    stream_terrain(&mut world);
    update_terrain_foliage(&mut world);
    let (first, _) = patches(&world);
    assert_eq!(first, MAX_PATCHES_PER_FRAME, "a few patches a frame");
    for _ in 0..40 {
        stream_terrain(&mut world);
        update_terrain_foliage(&mut world);
    }
    let (count, instances) = patches(&world);
    // Up to 16 × 16 grass patches of 4 m over the tile (those within the grass's cull distance
    // of the camera), and the tree layer's one.
    assert!(count > first && count <= 16 * 16 + 1, "{count} patches");
    // The painted quarter: 128² cells of 0.25 m at 2 per m² is about 2048 blades, plus 2 trees.
    assert!((1900..=2200).contains(&instances), "{instances} instances");

    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    assert!(
        stats.foliage_candidates > 0 && stats.foliage_instances > 0,
        "{stats:?}"
    );
    world.insert_resource(renderer);

    // The same terrain grows the same grass.
    clear_scene(&mut world);
    assert!(
        world
            .resource::<Renderer>()
            .unwrap()
            .foliage(foliage)
            .is_none(),
        "the foliage goes with its terrain"
    );
    load_scene_file(&mut world, &level).unwrap();
    let woods = named(&world, "Woods");
    let foliage = world.get::<FoliageRenderer>(woods).unwrap().foliage;
    for _ in 0..41 {
        stream_terrain(&mut world);
        update_terrain_foliage(&mut world);
    }
    let again = world
        .resource::<Renderer>()
        .unwrap()
        .foliage(foliage)
        .map(|set| set.instance_count())
        .unwrap();
    assert_eq!(again, instances);
}

/// A tree layer drawn as virtual geometry (Phase 86d): the foliage file's `virtual_geometry`
/// makes its first level a cluster DAG, and the trees are offered to the traversal rather than
/// drawn by the foliage cull.
#[test]
fn a_tree_layer_drawn_as_virtual_geometry_offers_its_trees_to_the_traversal() {
    use ackee_engine::terrain_foliage::update_terrain_foliage;
    use ackee_engine::terrain_streaming::stream_terrain;

    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if !renderer.caps().gpu_driven {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let dir = support::scratch("terrain", "virtual_trees");
    wooded_terrain(&dir);
    std::fs::write(
        dir.join("foliage/tree.foliage.ron"),
        r#"(version: 1, lods: [(mesh: "foliage/cube.gltf", distance: 200.0)], cull_distance: 200.0, shadows: true, virtual_geometry: true)"#,
    )
    .unwrap();
    let level = dir.join("view.ron");
    std::fs::write(
        &level,
        r#"(entities: [
            (transform: (translation: (-16.0, 30.0, -15.99), look_at: Some((-16.0, 0.0, -16.0))), camera: Some(())),
            (directional_light: Some(())),
            (name: Some("Woods"), terrain: Some((asset: "terrain/woods.terrain.ron", world_size: 64.0, height_scale: 20.0))),
        ])"#,
    )
    .unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, &level).unwrap();
    for _ in 0..41 {
        stream_terrain(&mut world);
        update_terrain_foliage(&mut world);
    }
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    for _ in 0..4 {
        renderer.render_world(&world).unwrap();
    }
    let stats = renderer.stats();
    assert_eq!(
        stats.vg_instances, 2,
        "the two painted trees were not offered to the traversal: {stats:?}"
    );
    world.insert_resource(renderer);
}

const HILLS: &str = r#"(
    entities: [
        (
            name: Some("Hills"),
            transform: (translation: (12.0, -8.0, -30.0)),
            terrain: Some((asset: "terrain/hills.terrain.ron", world_size: 500.0, height_scale: 90.0)),
        ),
        (
            name: Some("Survey"),
            transform: (translation: (12.0, 0.0, -30.0)),
            streaming_source: Some((collider_radius: 400.0)),
        ),
    ],
)"#;

/// Done-when: the ground height gameplay code gets (`terrain_height_at`, scripting API 1.8)
/// agrees with a physics raycast within 1 cm at 10,000 random points, and both find nothing
/// over the same holes.
#[test]
fn terrain_height_at_agrees_with_physics_raycasts() {
    use ackee_engine::game::{GameAssets, GamePlugin};
    use ackee_engine::physics::Physics;
    use ackee_engine::script_host::terrain_sample;

    let dir = support::scratch("terrain", "abi");
    let level = dir.join("hills.ron");
    std::fs::write(&level, HILLS).unwrap();
    let mut asset = TerrainAsset::from_heights((2, 2), vec![TerrainLayer::new("grass")], |x, z| {
        let (fx, fz) = (x as f32 * 0.021, z as f32 * 0.033);
        ((fx.sin() * fz.cos() * 0.5 + 0.5) * 52000.0 + (fz * 3.7).sin() * 4000.0 + 6000.0) as u16
    });
    for row in 30..60 {
        for column in 200..230 {
            asset.tile_mut(1, 1).set_hole(column, row, true);
        }
    }
    asset.save(&dir.join("terrain/hills.terrain.ron")).unwrap();
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: level,
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut game = app.into_simulation().unwrap();
    game.step().unwrap();
    game.step().unwrap();
    let world = game.world();
    let hills = named(world, "Hills");
    let physics = world.resource::<Physics>().unwrap();
    assert_eq!(physics.terrain_tiles(hills).len(), 4);

    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f32 / (1u64 << 53) as f32
    };
    let (mut worst, mut holes) = (0.0f32, 0);
    for _ in 0..10_000 {
        let x = 12.0 + (next() - 0.5) * 499.0;
        let z = -30.0 + (next() - 0.5) * 499.0;
        let sample = terrain_sample(world, x, z);
        let hit = physics.raycast(Vec3::new(x, 200.0, z), Vec3::NEG_Y, 400.0, None);
        match (sample, hit) {
            (Some(sample), Some(hit)) => {
                assert_eq!(hit.entity, hills);
                let error = (sample.height - hit.point.y).abs();
                worst = worst.max(error);
                assert!(
                    error < 0.01,
                    "at ({x}, {z}): {} vs {}",
                    sample.height,
                    hit.point.y
                );
            }
            (None, None) => holes += 1,
            (sample, hit) => panic!("at ({x}, {z}): {sample:?} vs {hit:?}"),
        }
    }
    assert!(holes > 0, "some points fall in the hole");
    eprintln!("worst difference {worst} m, {holes} points over the hole");
}

/// The terrain half of the connect check: a server serves the island it loaded, and only
/// clients standing on the same ground join. Another install directory is fine — the hash
/// follows the terrain's content, not its path — but an edited tile, another placement or no
/// terrain at all is refused, with both hashes to compare.
#[test]
fn clients_join_only_with_the_servers_terrain() {
    use ackee_engine::Simulation;
    use ackee_engine::game::{GameAssets, GamePlugin};
    use ackee_engine::net::{ClientState, LeaveReason, LoopbackHub, NetRole, Refusal};
    use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
    use ackee_engine::terrain_streaming::terrain_hash;

    const HIGHER: &str = r#"(
    entities: [
        (
            name: Some("Island"),
            transform: (translation: (0.0, -2.0, 0.0)),
            terrain: Some((asset: "terrain/island.terrain.ron", world_size: 500.0, height_scale: 90.0)),
        ),
    ],
)"#;
    const NO_TERRAIN: &str = r#"(entities: [(name: Some("Island"))])"#;

    // Installs of the same game: the server's, one exactly like it, one whose terrain has an
    // edited tile, one whose terrain stands 10 m taller, and one without terrain.
    let install = |name: &str, level_text: &str, edit: bool| {
        let dir = support::scratch("terrain", &format!("net_{name}"));
        std::fs::write(dir.join("level.ron"), level_text).unwrap();
        let mut terrain = island_terrain();
        if edit {
            terrain.tile_mut(0, 0).set_height(12, 34, 60_000);
        }
        terrain
            .save(&dir.join("terrain/island.terrain.ron"))
            .unwrap();
        let mut app = App::new();
        app.add_plugin(GamePlugin {
            assets: GameAssets {
                root: dir.clone(),
                scene: dir.join("level.ron"),
                save_dir: dir.join("saves"),
            },
            input_map: None,
            audio_output: false,
            hot_reload: false,
            physics_layers: Default::default(),
            net: Default::default(),
        });
        app.into_simulation().unwrap()
    };

    let mut server = install("server", LEVEL, false);
    let mut same = install("same", LEVEL, false);
    let mut edited = install("edited", LEVEL, true);
    let mut higher = install("higher", HIGHER, false);
    let mut plain = install("plain", NO_TERRAIN, false);

    // The hash follows the terrain's content and where the level puts it, not the install.
    let island = terrain_hash(server.world());
    assert_ne!(island, 0);
    assert_eq!(terrain_hash(same.world()), island, "another directory");
    assert_ne!(terrain_hash(edited.world()), island, "an edited tile");
    assert_ne!(terrain_hash(higher.world()), island, "another height scale");
    assert_eq!(terrain_hash(plain.world()), 0, "no terrain");

    let hub = LoopbackHub::new();
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    for client in [&mut same, &mut edited, &mut higher, &mut plain] {
        start_client(client.world_mut(), hub.client()).unwrap();
    }
    for _ in 0..5 {
        for game in [&mut server, &mut same, &mut edited, &mut higher, &mut plain] {
            game.step().unwrap();
        }
    }

    let state = |game: &Simulation| {
        game.world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .state()
            .clone()
    };
    assert!(
        matches!(state(&same), ClientState::Joined { .. }),
        "{:?}",
        state(&same)
    );
    for (game, name) in [(&edited, "edited"), (&higher, "higher"), (&plain, "plain")] {
        let refusal = match state(game) {
            ClientState::Ended(LeaveReason::Refused(refusal)) => refusal,
            other => panic!("{name}: {other:?}"),
        };
        let Refusal::Terrain { server, client } = refusal else {
            panic!("{name}: {refusal:?}");
        };
        assert_eq!(server, island, "{name}");
        assert_eq!(client, terrain_hash(game.world()), "{name}");
    }
    assert_eq!(
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .clients()
            .len(),
        1,
        "only the matching client joined"
    );
}
