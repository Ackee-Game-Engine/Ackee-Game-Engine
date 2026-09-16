//! Terrain editing: sculpting across tile edges as one undo step, painting layers, holes, grass
//! and trees, saving only changed tiles and reloading them byte for byte, heightmap import and
//! export, creating terrains, and unsaved edits reaching play mode.

use std::path::{Path, PathBuf};

use ackee_editor_core::terrain::{Brush, BrushTool};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::terrain::{
    StreamingRequest, TerrainAsset, TerrainLayer, TerrainStream, TileData, tile_path,
};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// The island terrain's entity sits here; its 2 × 2 tiles of 128 m meet at (10, -5).
const ORIGIN: Vec3 = Vec3::new(10.0, 0.0, -5.0);
/// Flat ground at 16 m (of a 64 m height scale).
const GROUND: u16 = 16384;

/// A private directory with a flat 2 × 2 terrain (two layers, one tree layer) and a scene
/// placing it.
fn stage(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut asset = TerrainAsset::from_heights(
        (2, 2),
        vec![TerrainLayer::new("grass"), TerrainLayer::new("sand")],
        |_, _| GROUND,
    );
    asset.manifest.trees = vec!["foliage/pine.foliage.ron".into()];
    asset.save(&dir.join("terrain/island.terrain.ron")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Island"), transform: (translation: (10.0, 0.0, -5.0)), terrain: Some((asset: "terrain/island.terrain.ron", world_size: 256.0, height_scale: 64.0))),
])"#,
    )
    .unwrap();
    dir
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap()
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

fn tiles(editor: &mut Editor, entity: Entity) -> Vec<TileData> {
    (0..2)
        .flat_map(|z| (0..2).map(move |x| (x, z)))
        .map(|(x, z)| editor.terrain_tile(entity, x, z).unwrap())
        .collect()
}

fn stroke(editor: &mut Editor, entity: Entity, brush: Brush, at: Vec3, dabs: usize) {
    for _ in 0..dabs {
        editor.terrain_dab(entity, &brush, at, 1.0).unwrap();
    }
    editor.end_interaction();
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// Done-when: sculpting passes editor tests. A raise stroke over the corner four tiles share
/// changes all four alike, is one undo step, and undo and redo restore exactly.
#[test]
fn sculpting_across_tile_edges_is_one_undo_step() {
    let dir = stage("terrain_sculpt");
    let mut editor = open(&dir);
    let island = find(&editor, "Island");
    let ground = editor.terrain_height(island, ORIGIN.x, ORIGIN.z).unwrap();
    assert!(close(ground, 16.0), "{ground}");
    let original = tiles(&mut editor, island);

    let raise = Brush {
        tool: BrushTool::Raise,
        radius: 6.0,
        strength: 1.0,
        hardness: 0.5,
        ..Default::default()
    };
    for _ in 0..5 {
        editor
            .terrain_dab(island, &raise, ORIGIN + Vec3::Y * ground, 1.0)
            .unwrap();
    }
    assert!(editor.terrain_stroke_active());
    assert_eq!(
        editor.history().undo_labels().count(),
        0,
        "not recorded mid-stroke"
    );
    editor.end_interaction();
    assert!(!editor.terrain_stroke_active());
    assert_eq!(
        editor.history().undo_labels().collect::<Vec<_>>(),
        ["Raise terrain"]
    );
    assert!(editor.is_dirty());

    let top = editor.terrain_height(island, ORIGIN.x, ORIGIN.z).unwrap();
    assert!(close(top, 21.0), "five dabs of a metre: {top}");
    // Partly raised in the falloff, untouched past the radius.
    let slope = editor
        .terrain_height(island, ORIGIN.x + 4.5, ORIGIN.z)
        .unwrap();
    assert!(slope > 16.2 && slope < 20.8, "{slope}");
    let outside = editor
        .terrain_height(island, ORIGIN.x + 7.0, ORIGIN.z)
        .unwrap();
    assert!(close(outside, ground), "{outside}");
    // The shared corner vertex is raised in every tile that has it.
    let raised = tiles(&mut editor, island);
    let corner = raised[0].height(256, 256);
    assert!(corner > GROUND);
    assert_eq!(raised[1].height(0, 256), corner);
    assert_eq!(raised[2].height(256, 0), corner);
    assert_eq!(raised[3].height(0, 0), corner);
    for row in 0..=256 {
        assert_eq!(raised[0].height(256, row), raised[1].height(0, row));
        assert_eq!(raised[0].height(row, 256), raised[2].height(row, 0));
    }

    editor.undo().unwrap();
    assert_eq!(
        tiles(&mut editor, island),
        original,
        "undo restores every tile exactly"
    );
    editor.redo().unwrap();
    assert_eq!(tiles(&mut editor, island), raised);

    // Smoothing lowers the peak; flattening pulls ground toward where its stroke started.
    let smooth = Brush {
        tool: BrushTool::Smooth,
        ..raise
    };
    stroke(&mut editor, island, smooth, ORIGIN + Vec3::Y * top, 10);
    let smoothed = editor.terrain_height(island, ORIGIN.x, ORIGIN.z).unwrap();
    assert!(smoothed < top - 0.01, "{smoothed} < {top}");
    let flatten = Brush {
        tool: BrushTool::Flatten,
        radius: 10.0,
        ..raise
    };
    let start = ORIGIN + Vec3::new(9.0, ground, 0.0);
    for at in [start, ORIGIN] {
        for _ in 0..20 {
            editor.terrain_dab(island, &flatten, at, 1.0).unwrap();
        }
    }
    editor.end_interaction();
    let flattened = editor.terrain_height(island, ORIGIN.x, ORIGIN.z).unwrap();
    assert!(close(flattened, ground), "{flattened}");

    // Noise is the same for the same seed; a ramp climbs from its start to its end.
    let noise = Brush {
        tool: BrushTool::Noise,
        radius: 20.0,
        seed: 7,
        noise_size: 5.0,
        ..raise
    };
    let noisy_at = ORIGIN + Vec3::new(-40.0, ground, -40.0);
    stroke(&mut editor, island, noise, noisy_at, 1);
    let first = tiles(&mut editor, island);
    editor.undo().unwrap();
    stroke(&mut editor, island, noise, noisy_at, 1);
    assert_eq!(tiles(&mut editor, island), first, "noise is deterministic");
    assert_ne!(first, raised);

    editor.undo().unwrap();
    let hill = ORIGIN + Vec3::new(40.0, 0.0, 40.0);
    stroke(&mut editor, island, raise, hill, 10);
    let hill_top = editor.terrain_height(island, hill.x, hill.z).unwrap();
    let ramp = Brush {
        tool: BrushTool::Ramp,
        radius: 3.0,
        hardness: 1.0,
        ..raise
    };
    let foot = ORIGIN + Vec3::new(40.0, 0.0, 10.0);
    for step in 0..=10 {
        let at = foot.lerp(hill, step as f32 / 10.0);
        editor.terrain_dab(island, &ramp, at, 1.0).unwrap();
    }
    editor.end_interaction();
    let middle = editor
        .terrain_height(island, foot.x, (foot.z + hill.z) / 2.0)
        .unwrap();
    assert!(hill_top > ground + 9.0, "{hill_top}");
    assert!(
        close(middle, (ground + hill_top) / 2.0),
        "halfway up the ramp: {middle}, between {ground} and {hill_top}"
    );
}

/// Done-when: painting passes editor tests. Layers, holes, grass and trees paint and erase,
/// each stroke undoes on its own, and undoing them all restores the tiles.
#[test]
fn painting_layers_holes_grass_and_trees() {
    let dir = stage("terrain_paint");
    let mut editor = open(&dir);
    let island = find(&editor, "Island");
    let original = tiles(&mut editor, island);
    // Tile (0, 0)'s vertex (100, 100) is at x = -68, z = -83.
    let spot = ORIGIN + Vec3::new(-78.0, 16.0, -78.0);
    let base = Brush {
        radius: 4.0,
        strength: 1.0,
        hardness: 0.5,
        ..Default::default()
    };

    stroke(
        &mut editor,
        island,
        Brush {
            tool: BrushTool::Paint { layer: 1 },
            ..base
        },
        spot,
        1,
    );
    let tile = editor.terrain_tile(island, 0, 0).unwrap();
    assert_eq!(tile.splat(100, 100), [0, 255, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        tile.splat(120, 100),
        [255, 0, 0, 0, 0, 0, 0, 0],
        "outside the brush"
    );
    let partial = tile.splat(107, 100);
    assert!(
        partial[1] > 0 && partial[1] < 255 && partial[0] > 0,
        "{partial:?}"
    );
    assert!(
        editor
            .terrain_dab(
                island,
                &Brush {
                    tool: BrushTool::Paint { layer: 5 },
                    ..base
                },
                spot,
                1.0
            )
            .is_err(),
        "the terrain has two layers"
    );

    stroke(
        &mut editor,
        island,
        Brush {
            tool: BrushTool::Hole,
            ..base
        },
        spot,
        1,
    );
    assert!(editor.terrain_tile(island, 0, 0).unwrap().is_hole(99, 99));
    assert_eq!(
        editor.terrain_height(island, spot.x - 0.25, spot.z - 0.25),
        None
    );
    stroke(
        &mut editor,
        island,
        Brush {
            tool: BrushTool::FillHole,
            ..base
        },
        spot,
        1,
    );
    assert!(!editor.terrain_tile(island, 0, 0).unwrap().has_holes());

    stroke(
        &mut editor,
        island,
        Brush {
            tool: BrushTool::Grass,
            ..base
        },
        spot,
        1,
    );
    let tile = editor.terrain_tile(island, 0, 0).unwrap();
    assert_eq!(tile.density(100, 100), 255);
    assert_eq!(tile.density(120, 100), 0);

    let trees = Brush {
        tool: BrushTool::Trees { layer: 0 },
        radius: 12.0,
        spacing: 4.0,
        seed: 3,
        ..base
    };
    stroke(&mut editor, island, trees, spot, 1);
    let planted = editor.terrain_tile(island, 0, 0).unwrap().trees().to_vec();
    assert!(planted.len() >= 8, "{} trees", planted.len());
    let world = |tree: &ackee_engine::terrain::TreeInstance| {
        (
            ORIGIN.x - 128.0 + tree.column * 0.5,
            ORIGIN.z - 128.0 + tree.row * 0.5,
        )
    };
    for (i, a) in planted.iter().enumerate() {
        let (ax, az) = world(a);
        assert!(((ax - spot.x).powi(2) + (az - spot.z).powi(2)).sqrt() < 12.0);
        for b in &planted[i + 1..] {
            let (bx, bz) = world(b);
            assert!(
                ((ax - bx).powi(2) + (az - bz).powi(2)).sqrt() >= 2.0,
                "spacing"
            );
        }
    }
    stroke(&mut editor, island, trees, spot, 3);
    assert_eq!(
        editor.terrain_tile(island, 0, 0).unwrap().trees(),
        &planted[..],
        "painting the same place again adds nothing"
    );
    assert!(
        editor
            .terrain_dab(
                island,
                &Brush {
                    tool: BrushTool::Trees { layer: 1 },
                    ..trees
                },
                spot,
                1.0
            )
            .is_err(),
        "the manifest has one tree layer"
    );
    editor.end_interaction();
    stroke(
        &mut editor,
        island,
        Brush {
            tool: BrushTool::EraseTrees,
            ..trees
        },
        spot,
        1,
    );
    assert!(
        editor
            .terrain_tile(island, 0, 0)
            .unwrap()
            .trees()
            .is_empty()
    );

    assert_eq!(
        editor.history().undo_labels().collect::<Vec<_>>(),
        [
            "Paint terrain layer",
            "Cut terrain holes",
            "Fill terrain holes",
            "Paint grass",
            "Paint trees",
            "Erase trees"
        ]
    );
    editor.undo().unwrap();
    assert_eq!(
        editor.terrain_tile(island, 0, 0).unwrap().trees(),
        &planted[..]
    );
    while editor.history().undo_label().is_some() {
        editor.undo().unwrap();
    }
    assert_eq!(tiles(&mut editor, island), original);
}

/// Done-when: saving then reloading gives byte-identical files. Only the edited tile is
/// written, the manifest records its new hash, and a reopened editor saves nothing new.
#[test]
fn saving_writes_changed_tiles_and_reloads_byte_identical() {
    let dir = stage("terrain_save");
    let manifest = dir.join("terrain/island.terrain.ron");
    let files = |dir: &Path| -> Vec<Vec<u8>> {
        let mut bytes = vec![std::fs::read(dir.join("terrain/island.terrain.ron")).unwrap()];
        for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            bytes.push(std::fs::read(tile_path(&manifest, x, z)).unwrap());
        }
        bytes
    };
    let before = files(&dir);
    let mut editor = open(&dir);
    let island = find(&editor, "Island");
    // Inside tile (0, 0), away from its edges.
    let spot = ORIGIN + Vec3::new(-78.0, 16.0, -78.0);
    let raise = Brush {
        radius: 5.0,
        strength: 1.0,
        ..Default::default()
    };
    stroke(&mut editor, island, raise, spot, 3);
    stroke(
        &mut editor,
        island,
        Brush {
            tool: BrushTool::Trees { layer: 0 },
            radius: 10.0,
            spacing: 3.0,
            ..raise
        },
        spot,
        1,
    );
    editor.save().unwrap();
    assert!(!editor.is_dirty());
    let saved = files(&dir);
    assert_ne!(saved[0], before[0], "the manifest records the new hash");
    assert_ne!(saved[1], before[1], "tile (0, 0) was written");
    assert_eq!(&saved[2..], &before[2..], "the other tiles were not");

    // The saved terrain loads with its hashes and holds the edit.
    let edited = editor.terrain_tile(island, 0, 0).unwrap();
    let loaded = TerrainAsset::load(&manifest).unwrap();
    assert_eq!(loaded.tile(0, 0), &edited);
    assert!(!edited.trees().is_empty());
    loaded.check_seams().unwrap();

    // Saving again, and reopening and saving, changes no byte.
    editor.save().unwrap();
    assert_eq!(files(&dir), saved);
    drop(editor);
    let mut reopened = open(&dir);
    let island = find(&reopened, "Island");
    assert_eq!(reopened.terrain_tile(island, 0, 0).unwrap(), edited);
    reopened.save().unwrap();
    assert_eq!(files(&dir), saved);

    // Undo after saving is a change to save again; saving it restores the original bytes.
    let mut editor = reopened;
    stroke(&mut editor, island, raise, spot, 1);
    editor.undo().unwrap();
    editor.save().unwrap();
    assert_eq!(files(&dir), saved);
}

/// Creating terrains, and heightmaps imported and exported as 16-bit PNG and RAW.
#[test]
fn created_terrains_take_and_give_heightmaps() {
    let dir = stage("terrain_heightmaps");
    let mut editor = open(&dir);
    let hills = editor.create_terrain("hills", (1, 2), 128.0, 50.0).unwrap();
    assert!(dir.join("terrain/hills.terrain.ron").is_file());
    assert!(tile_path(&dir.join("terrain/hills.terrain.ron"), 0, 1).is_file());
    assert_eq!(editor.selection(), Some(hills));
    assert!(
        editor.create_terrain("hills", (1, 1), 64.0, 10.0).is_err(),
        "exists"
    );
    assert!(
        editor
            .create_terrain("bad/name", (1, 1), 64.0, 10.0)
            .is_err()
    );
    assert!(editor.create_terrain("huge", (65, 1), 64.0, 10.0).is_err());

    // 257 × 513 samples: a slope along X plus waves along Z.
    let height = |x: u32, z: u32| {
        (x * 200 + (f64::from(z) * 0.05).sin().mul_add(3000.0, 3000.0) as u32) as u16
    };
    let (width, depth) = (257u32, 513u32);
    let png = dir.join("terrain/in.png");
    let samples: Vec<u16> = (0..depth)
        .flat_map(|z| (0..width).map(move |x| height(x, z)))
        .collect();
    image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(width, depth, samples.clone())
        .unwrap()
        .save(&png)
        .unwrap();
    editor.import_heightmap(hills, &png).unwrap();
    assert_eq!(editor.history().undo_label(), Some("Import heightmap"));
    let tile = editor.terrain_tile(hills, 0, 1).unwrap();
    assert_eq!(tile.height(10, 3), height(10, 256 + 3));
    assert_eq!(
        editor.terrain_tile(hills, 0, 0).unwrap().height(7, 256),
        tile.height(7, 0),
        "the shared edge"
    );

    let raw = dir.join("terrain/out.r16");
    editor.export_heightmap(hills, &raw).unwrap();
    let bytes = std::fs::read(&raw).unwrap();
    let exported: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect();
    assert_eq!(exported, samples);
    let png_out = dir.join("terrain/out.png");
    editor.export_heightmap(hills, &png_out).unwrap();
    assert_eq!(
        image::open(&png_out).unwrap().into_luma16().into_raw(),
        samples
    );

    // RAW imports too; wrong sizes and formats are refused.
    editor.undo().unwrap();
    assert_eq!(editor.terrain_tile(hills, 0, 1).unwrap(), TileData::flat(0));
    editor.import_heightmap(hills, &raw).unwrap();
    assert_eq!(
        editor.terrain_tile(hills, 0, 1).unwrap().height(10, 3),
        height(10, 259)
    );
    std::fs::write(dir.join("terrain/short.raw"), [0u8; 10]).unwrap();
    let error = editor
        .import_heightmap(hills, &dir.join("terrain/short.raw"))
        .unwrap_err();
    assert!(error.contains("257 × 513"), "{error}");
    assert!(
        editor
            .import_heightmap(hills, &dir.join("terrain/in.jpg"))
            .is_err()
    );

    // Undo removes the created entity; the files stay.
    while editor.history().undo_label().is_some() {
        editor.undo().unwrap();
    }
    assert!(editor.hierarchy().iter().all(|row| row.label != "hills"));
    assert!(dir.join("terrain/hills.terrain.ron").is_file());
}

/// Play mode streams the edited tiles from memory, before they are saved.
#[test]
fn play_mode_streams_unsaved_edits() {
    let dir = stage("terrain_play");
    let mut editor = open(&dir);
    let island = find(&editor, "Island");
    let spot = ORIGIN + Vec3::new(-78.0, 16.0, -78.0);
    stroke(
        &mut editor,
        island,
        Brush {
            radius: 5.0,
            strength: 1.0,
            ..Default::default()
        },
        spot,
        4,
    );
    let edited = editor.terrain_tile(island, 0, 0).unwrap();
    assert_ne!(edited, TileData::flat(GROUND));
    editor.play();
    let world = editor.world_mut();
    let entity = world
        .query_ref::<(Entity, &TerrainStream)>()
        .map(|(entity, _)| entity)
        .next()
        .expect("the play world has the terrain");
    let stream = &mut world.get_mut::<TerrainStream>(entity).unwrap().0;
    stream.update(&[StreamingRequest {
        position: spot - ORIGIN,
        reach: 0.0,
        required: 1.0,
    }]);
    assert!(stream.has_tile_override(0, 0));
    assert_eq!(**stream.tile_data(0, 0).unwrap(), edited);
    editor.stop();
    // Stopping respawns the scene; the edit is still there.
    let island = find(&editor, "Island");
    assert_eq!(editor.terrain_tile(island, 0, 0).unwrap(), edited);
}
