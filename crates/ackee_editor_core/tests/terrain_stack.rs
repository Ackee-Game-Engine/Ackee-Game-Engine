//! A terrain's layer stack in the editor (Phase 51a): adding a generator layer rebuilds the
//! tiles as one undo step, undo restores the stack and the tiles, sculpting goes into the
//! selected paint layer, and saving writes the stack into the manifest.

use std::path::{Path, PathBuf};

use ackee_editor_core::terrain::{Brush, BrushTool};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::terrain::{
    StackBlend, StackLayer, StackSource, TerrainAsset, TerrainLayer, TerrainManifest, TileData,
};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

const GRAPH: &str = r#"(
    seed: 3,
    world_size: 256.0,
    height_range: 64.0,
    tiles: (2, 2),
    nodes: [
        (name: "hill", op: Mountain(center: (0.5, 0.5), radius: 0.3, height: 0.6)),
        (name: "ground", op: Fbm(frequency: 4.0, octaves: 3)),
        (name: "low", op: Scale(input: "ground", scale: 0.1)),
        (name: "land", op: Add(a: "hill", b: "low")),
    ],
    outputs: (height: "land"),
)"#;

fn stage(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut asset = TerrainAsset::from_heights(
        (2, 2),
        vec![TerrainLayer::new("grass"), TerrainLayer::new("rock")],
        |_, _| 16384,
    );
    asset.save(&dir.join("terrain/vale.terrain.ron")).unwrap();
    std::fs::write(dir.join("terrain/vale.terraingen.ron"), GRAPH).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Vale"), terrain: Some((asset: "terrain/vale.terrain.ron", world_size: 256.0, height_scale: 64.0))),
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

fn find(editor: &Editor) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == "Vale")
        .unwrap()
        .entity
}

fn tiles(editor: &mut Editor, entity: Entity) -> Vec<TileData> {
    (0..2)
        .flat_map(|z| (0..2).map(move |x| (x, z)))
        .map(|(x, z)| editor.terrain_tile(entity, x, z).unwrap())
        .collect()
}

fn generator() -> StackLayer {
    StackLayer {
        name: "Generator".into(),
        visible: true,
        opacity: 1.0,
        blend: StackBlend::Alpha,
        source: StackSource::Generator {
            graph: "vale.terraingen.ron".into(),
        },
    }
}

#[test]
fn a_generator_layer_rebuilds_the_tiles_and_undo_restores_stack_and_tiles() {
    let dir = stage("stack_undo");
    let mut editor = open(&dir);
    let vale = find(&editor);
    let flat = tiles(&mut editor, vale);

    editor.add_terrain_layer(vale, generator(), None).unwrap();
    let stack = editor.terrain_stack(vale).unwrap();
    assert_eq!(stack.len(), 2, "a base layer and the generator");
    assert!(matches!(stack[0].source, StackSource::Paint { .. }));
    let generated = tiles(&mut editor, vale);
    assert_ne!(generated, flat);

    // Hiding the generator gives back the flat ground; showing it again, the hill.
    let mut hidden = stack.clone();
    hidden[1].visible = false;
    editor.set_terrain_stack(vale, hidden, "Hide").unwrap();
    assert_eq!(tiles(&mut editor, vale), flat);
    editor.undo().unwrap();
    assert_eq!(tiles(&mut editor, vale), generated);
    assert_eq!(editor.terrain_stack(vale).unwrap(), stack);

    // Undo the generator, then the base layer: the terrain is as it was, without a stack.
    editor.undo().unwrap();
    editor.undo().unwrap();
    assert!(editor.terrain_stack(vale).unwrap().is_empty());
    assert_eq!(tiles(&mut editor, vale), flat);
    editor.redo().unwrap();
    editor.redo().unwrap();
    assert_eq!(tiles(&mut editor, vale), generated);

    // Saving writes the stack into the manifest.
    editor.save().unwrap();
    let manifest = TerrainManifest::load(&dir.join("terrain/vale.terrain.ron")).unwrap();
    assert_eq!(manifest.stack, stack);
}

#[test]
fn sculpting_writes_into_the_selected_paint_layer() {
    let dir = stage("stack_sculpt");
    let mut editor = open(&dir);
    let vale = find(&editor);
    editor.add_terrain_layer(vale, generator(), None).unwrap();
    editor
        .add_terrain_layer(vale, StackLayer::paint("Sculpt", StackBlend::Add), None)
        .unwrap();
    editor.select_terrain_layer(Some(2));
    let brush = Brush {
        tool: BrushTool::Raise,
        radius: 12.0,
        strength: 1.0,
        ..Brush::default()
    };
    for _ in 0..5 {
        editor
            .terrain_dab(vale, &brush, Vec3::new(-60.0, 0.0, -60.0), 1.0)
            .unwrap();
    }
    editor.end_interaction();
    let sculpted = tiles(&mut editor, vale);
    let stack = editor.terrain_stack(vale).unwrap();
    assert!(
        stack[2].painted((0, 0)).is_some(),
        "the stroke went into the Sculpt layer"
    );
    // Rebuilding from the stack gives back exactly what the stroke left, every tile.
    editor.rebuild_terrain_stack(vale).unwrap();
    let rebuilt = tiles(&mut editor, vale);
    for (i, (a, b)) in sculpted.iter().zip(&rebuilt).enumerate() {
        let worst = a
            .heights()
            .iter()
            .zip(b.heights())
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .max()
            .unwrap();
        assert_eq!(
            worst, 0,
            "rebuilding moved tile {i}'s ground by {worst} steps"
        );
        assert_eq!(a, b, "tile {i} is not what the stroke left");
    }
    // And hiding the Sculpt layer takes the stroke away.
    let mut hidden = stack.clone();
    hidden[2].visible = false;
    editor
        .set_terrain_stack(vale, hidden, "Hide sculpt")
        .unwrap();
    assert_ne!(tiles(&mut editor, vale)[0], sculpted[0]);
}
