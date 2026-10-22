//! A terrain's stack files in the editor (Phase 51h): a generator graph edited node by node
//! with its own undo and a live preview, a scatter edited and applied, and the stack rebuilt
//! from what was applied.

use std::path::PathBuf;

use ackee_editor_core::terrain_files::{
    add_node, default_op, node_kinds, op_kind, preview_graph, remove_node, rename_node,
};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::terrain::{
    StackBlend, StackLayer, StackSource, TerrainAsset, TerrainLayer, TileData,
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

const SCATTER: &str = r#"(seed: 4, cell: 32.0, layers: [
    (name: "pines", place: Tree(0), radius: 6.0, slope: Some((0.0, 40.0))),
])"#;

fn stage(name: &str) -> (PathBuf, Editor, Entity) {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("terrain")).unwrap();
    let mut asset =
        TerrainAsset::from_heights((2, 2), vec![TerrainLayer::new("grass")], |_, _| 1000);
    asset.manifest.trees = vec!["foliage/pine.foliage.ron".into()];
    asset.save(&dir.join("terrain/vale.terrain.ron")).unwrap();
    std::fs::write(dir.join("terrain/vale.terraingen.ron"), GRAPH).unwrap();
    std::fs::write(dir.join("terrain/forest.scatter.ron"), SCATTER).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Vale"), terrain: Some((asset: "terrain/vale.terrain.ron", world_size: 256.0, height_scale: 64.0))),
])"#,
    )
    .unwrap();
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    let vale = editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == "Vale")
        .unwrap()
        .entity;
    (dir, editor, vale)
}

fn layer(name: &str, source: StackSource) -> StackLayer {
    StackLayer {
        name: name.into(),
        visible: true,
        opacity: 1.0,
        blend: StackBlend::Alpha,
        source,
    }
}

fn tiles(editor: &mut Editor, entity: Entity) -> Vec<TileData> {
    (0..2)
        .flat_map(|z| (0..2).map(move |x| (x, z)))
        .map(|(x, z)| editor.terrain_tile(entity, x, z).unwrap())
        .collect()
}

#[test]
fn a_generator_graph_is_edited_node_by_node_with_its_own_undo() {
    let (dir, mut editor, vale) = stage("terrain_graph_edit");
    editor
        .add_terrain_layer(
            vale,
            layer(
                "Valley",
                StackSource::Generator {
                    graph: "vale.terraingen.ron".into(),
                },
            ),
            None,
        )
        .unwrap();
    let before = tiles(&mut editor, vale);

    let file = editor
        .terrain_graph_file(vale, "vale.terraingen.ron")
        .unwrap();
    assert!(!file.dirty());
    // Every kind the menu offers makes a node that checks.
    for kind in node_kinds() {
        let op = default_op(kind, "land", "hill").unwrap();
        assert_eq!(op_kind(&op), *kind);
    }
    // A ridge added and made the height; the seed changed.
    file.edit(|graph| {
        let name = add_node(graph, "ridges", default_op("Ridged", "", "").unwrap());
        let mixed = add_node(
            graph,
            "mixed",
            ackee_engine::terragen::graph::Op::Max {
                a: "land".into(),
                b: name,
            },
        );
        graph.outputs.height = mixed;
        Ok(())
    })
    .unwrap();
    file.edit(|graph| {
        graph.seed = 9;
        Ok(())
    })
    .unwrap();
    assert!(file.dirty() && file.can_undo());
    // Wiring to a node that does not exist is refused, and leaves the graph as it was.
    let refused = file.edit(|graph| {
        graph.outputs.height = "nowhere".into();
        Ok(())
    });
    assert!(refused.is_err());
    assert_eq!(file.value().outputs.height, "mixed");
    // A node that is read cannot go; renaming it follows its wires and the outputs.
    assert!(file.edit(|graph| remove_node(graph, "land")).is_err());
    file.edit(|graph| rename_node(graph, "land", "valley"))
        .unwrap();
    let graph = file.value().clone();
    assert!(graph.nodes.iter().any(|n| n.name == "valley"));
    assert!(
        matches!(&graph.nodes.iter().find(|n| n.name == "mixed").unwrap().op,
        ackee_engine::terragen::graph::Op::Max { a, .. } if a == "valley")
    );
    // Undo and redo walk the file's own history.
    assert!(file.undo());
    assert!(file.value().nodes.iter().any(|n| n.name == "land"));
    assert!(file.redo());
    assert!(file.value().nodes.iter().any(|n| n.name == "valley"));

    // Applying writes the file and rebuilds the tiles from it, as one undo step of the scene.
    let changed = editor.apply_terrain_files(vale).unwrap();
    assert!(!changed.is_empty());
    let written = std::fs::read_to_string(dir.join("terrain/vale.terraingen.ron")).unwrap();
    assert!(
        written.contains("valley") && written.contains("seed: 9"),
        "{written}"
    );
    let after = tiles(&mut editor, vale);
    assert_ne!(after, before);
    editor.undo().unwrap();
    assert_eq!(tiles(&mut editor, vale), before);
    // Nothing more to write: applying again changes nothing.
    editor.redo().unwrap();
    assert!(editor.apply_terrain_files(vale).unwrap().is_empty());
}

#[test]
fn the_generator_previews_any_node() {
    let (dir, _editor, _vale) = stage("terrain_preview");
    let graph = ackee_engine::terragen::graph::Graph::parse(GRAPH).unwrap();
    let preview = preview_graph(&graph, &dir.join("terrain"), "land", 128).unwrap();
    assert_eq!((preview.width, preview.height), (128, 128));
    assert_eq!(preview.image.rgba8.len(), 128 * 128 * 4);
    // The hill in the middle stands above the edges.
    let at = |x: u32, z: u32| preview.values[(z * preview.width + x) as usize];
    assert!(at(64, 64) > at(4, 4) + 0.3);
    if std::env::var_os("ACKEE_REQUIRE_GPU").is_some() {
        assert!(preview.gpu, "the preview ran on the GPU");
    }
    // A mask previews as grey.
    let low = preview_graph(&graph, &dir.join("terrain"), "low", 32).unwrap();
    assert!(low.values.iter().all(|v| (0.0..=0.11).contains(v)));
}

#[test]
fn a_scatter_is_edited_and_applied() {
    let (_dir, mut editor, vale) = stage("terrain_scatter_edit");
    editor
        .add_terrain_layer(
            vale,
            layer(
                "Valley",
                StackSource::Generator {
                    graph: "vale.terraingen.ron".into(),
                },
            ),
            None,
        )
        .unwrap();
    editor
        .add_terrain_layer(
            vale,
            layer(
                "Forest",
                StackSource::Scatter {
                    scatter: "forest.scatter.ron".into(),
                },
            ),
            None,
        )
        .unwrap();
    let count = |editor: &mut Editor| -> usize {
        tiles(editor, vale).iter().map(|t| t.trees().len()).sum()
    };
    let before = count(&mut editor);
    assert!(before > 50, "{before}");
    let file = editor
        .terrain_scatter_file(vale, "forest.scatter.ron")
        .unwrap();
    file.edit(|scatter| {
        scatter.layers[0].radius = 12.0;
        Ok(())
    })
    .unwrap();
    editor.apply_terrain_files(vale).unwrap();
    let after = count(&mut editor);
    assert!(after < before / 2, "{after} of {before}");
}

#[test]
fn the_brush_is_drawn_only_where_a_renderer_draws_decals() {
    let (_dir, mut editor, _vale) = stage("terrain_brush_decal");
    // A headless editor has no renderer: the outline lines are all there is.
    editor.show_terrain_brush(Some((ackee_engine::core::math::Vec3::ZERO, 8.0)));
    assert!(editor.terrain_brush_decal().is_none());
    editor.show_terrain_brush(None);
}
