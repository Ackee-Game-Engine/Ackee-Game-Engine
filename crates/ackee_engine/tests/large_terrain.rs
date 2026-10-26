//! Phase 55b: larger terrain tiles, in a game. A terrain stored in 512-cell tiles collides and
//! answers heights exactly as the same ground in 256-cell tiles; and one 2,000 km across,
//! moved by the floating origin so that the part under the camera is near `(0, 0, 0)`, collides
//! and answers there to the millimetre, as the same ground placed near the origin does.

mod support;

use std::path::Path;

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::script_host::terrain_sample;
use ackee_engine::terrain::{
    TerrainAsset, TerrainLayer, TerrainLayout, TerrainManifest, encode_pages, tile_path,
};

/// One function of a vertex of the ground, counted from the corner of its first page.
fn ground(x: u32, z: u32) -> u16 {
    let (fx, fz) = (x as f32 * 0.019, z as f32 * 0.027);
    ((fx.sin() * fz.cos() * 0.5 + 0.5) * 50_000.0 + (fz * 2.9).sin() * 3_000.0 + 8_000.0) as u16
}

/// The tile size, a length `f32` does not hold exactly: 250.3 m.
const TILE: f32 = 250.3;

fn level(dir: &Path, name: &str, terrain: &str, at: Vec3, world_size: f32, camera: Vec3) {
    std::fs::write(
        dir.join(name),
        format!(
            r#"(entities: [
                (name: Some("Camera"), transform: (translation: ({}, {}, {})), camera: Some(())),
                (name: Some("Ground"), transform: (translation: ({}, {}, {})),
                 terrain: Some((asset: "{terrain}", world_size: {world_size:?}, height_scale: 300.0))),
            ])"#,
            camera.x, camera.y, camera.z, at.x, at.y, at.z
        ),
    )
    .unwrap();
}

fn run(dir: &Path, scene: &str) -> ackee_engine::Simulation {
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join(scene),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut game = app.into_simulation().unwrap();
    for _ in 0..3 {
        game.step().unwrap();
    }
    game
}

/// Heights a raycast and a terrain sample find at points round `centre`, within the colliders'
/// reach of the camera there.
fn probe(game: &ackee_engine::Simulation, centre: Vec3) -> Vec<(f32, f32)> {
    let world = game.world();
    let physics = world.resource::<Physics>().unwrap();
    (0..400)
        .map(|i| {
            let x = centre.x - 45.0 + (i % 20) as f32 * 4.73;
            let z = centre.z - 45.0 + (i / 20) as f32 * 4.61;
            let hit = physics
                .raycast(Vec3::new(x, 900.0, z), Vec3::NEG_Y, 1800.0, None)
                .unwrap_or_else(|| panic!("no ground at ({x}, {z})"));
            let sample = terrain_sample(world, x, z).expect("a terrain sample");
            (hit.point.y, sample.height)
        })
        .collect()
}

#[test]
fn a_large_tile_terrain_collides_as_its_pages_do_near_and_far() {
    let dir = support::scratch("large_terrain", "collide");
    std::fs::create_dir_all(dir.join("terrain")).unwrap();
    let layers = vec![TerrainLayer::new("ground")];

    // The reference: four by two tiles of 256 cells.
    let small = TerrainAsset::from_heights((4, 2), layers.clone(), ground);
    let mut written = small.clone();
    written
        .save(&dir.join("terrain/small.terrain.ron"))
        .unwrap();
    // The same ground in two tiles of 512.
    let mut large = small.clone();
    large.manifest = large.manifest.clone().with_tile_cells(512);
    large.update_hashes();
    let report = large.save(&dir.join("terrain/large.terrain.ron")).unwrap();
    assert_eq!(report.written.len(), 2, "two files of 512 cells");

    // Near the origin the two are one ground, bit for bit: what physics and gameplay find.
    let width = 4.0 * TILE;
    let camera = Vec3::new(300.0, 120.0, 150.0);
    level(
        &dir,
        "small.ron",
        "terrain/small.terrain.ron",
        Vec3::ZERO,
        width,
        camera,
    );
    level(
        &dir,
        "large.ron",
        "terrain/large.terrain.ron",
        Vec3::ZERO,
        width,
        camera,
    );
    let reference = run(&dir, "small.ron");
    let paged = run(&dir, "large.ron");
    assert_eq!(probe(&reference, camera), probe(&paged, camera));

    // Far: a sparse terrain of 8192 × 8192 pages of 250.3 m (2,050 km across) holding the
    // same ground at pages (8000, 8000) to (8003, 8001), stored in two tiles of 512 cells. Its
    // entity stands where the floating origin has moved it, 977 km out, so those pages are
    // round the camera near (0, 0, 0).
    let pages: Vec<(u32, u32)> = (8000..8002)
        .flat_map(|z| (8000..8004).map(move |x| (x, z)))
        .collect();
    let mut far = TerrainManifest::sparse((8192, 8192), pages, layers).with_tile_cells(512);
    let far_path = dir.join("terrain/far.terrain.ron");
    std::fs::create_dir_all(ackee_engine::terrain::tile_dir(&far_path)).unwrap();
    for (sx, sz) in far.stored_coords() {
        let tiles: Vec<_> = far
            .pages_of(sx, sz)
            .into_iter()
            .map(|(x, z)| small.tile(x - 8000, z - 8000).clone())
            .collect();
        let bytes = encode_pages(512, &tiles);
        let hash = ackee_engine::vfs::content_hash(&bytes);
        std::fs::write(tile_path(&far_path, sx, sz), bytes).unwrap();
        for (x, z) in far.pages_of(sx, sz) {
            let index = far.tile_index(x, z);
            far.hashes[index] = hash;
        }
    }
    std::fs::write(&far_path, far.to_ron()).unwrap();
    let far_size = 8192.0 * TILE;
    let layout = TerrainLayout {
        tiles: (8192, 8192),
        world_size: far_size,
        height_scale: 300.0,
    };
    let corner = layout.tile_min_f64(8000, 8000);
    let at = Vec3::new(-977_171.0, 0.0, -977_168.0);
    // The reference ground placed with its first page's corner where the far one's is.
    let corner_world = [f64::from(at.x) + corner[0], f64::from(at.z) + corner[1]];
    assert!(
        corner_world[0].abs() < 2.0 && corner_world[1].abs() < 5.0,
        "{corner_world:?}"
    );
    let near_at = Vec3::new(
        (corner_world[0] + f64::from(width) / 2.0) as f32,
        0.0,
        (corner_world[1] + f64::from(2.0 * TILE) / 2.0) as f32,
    );
    level(
        &dir,
        "far.ron",
        "terrain/far.terrain.ron",
        at,
        far_size,
        camera,
    );
    level(
        &dir,
        "near.ron",
        "terrain/small.terrain.ron",
        near_at,
        width,
        camera,
    );
    let far_game = run(&dir, "far.ron");
    let near_game = run(&dir, "near.ron");
    let (far_heights, near_heights) = (probe(&far_game, camera), probe(&near_game, camera));
    let mut worst = 0.0f32;
    for (far, near) in far_heights.iter().zip(&near_heights) {
        worst = worst
            .max((far.0 - near.0).abs())
            .max((far.1 - near.1).abs());
    }
    // Within a millimetre: the far terrain's colliders and samples are placed in `f64`.
    assert!(
        worst < 1e-3,
        "the far terrain is {worst} m off the near one"
    );
    eprintln!("far terrain: worst difference {worst} m");
}
