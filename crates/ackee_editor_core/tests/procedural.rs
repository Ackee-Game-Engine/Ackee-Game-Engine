//! Procedural volumes in the editor (Phase 79c): a point graph regenerated inside a box, live,
//! with hand edits to its output that survive regeneration.

use std::path::PathBuf;

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::pcg::edits::key_of_name;
use ackee_engine::scene::format::{EntityDesc, ProceduralEdit};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

const GROVE: &str = r#"(seed: 7, cell: 16.0, nodes: [
    (id: "ground", op: Surface(radius: 5.0)),
    (id: "turn", op: Transform(yaw: (0.0, 360.0), scale: (0.8, 1.2)), inputs: ["ground"]),
    (id: "trees", op: Spawn(place: [Prefab("prefabs/tree.prefab.ron")]), inputs: ["turn"]),
])"#;

fn stage(name: &str) -> (PathBuf, Editor, Entity) {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("pcg")).unwrap();
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("pcg/grove.pcg.ron"), GROVE).unwrap();
    std::fs::write(dir.join("prefabs/tree.prefab.ron"), "(mesh: Some(Sphere))").unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Grove"), transform: (translation: (100.0, 2.0, 50.0)),
     procedural: Some((graph: "pcg/grove.pcg.ron", half_extents: (24.0, 10.0, 24.0), live: false)),
     children: [(name: Some("Bench"), transform: (translation: (1.0, 0.0, 1.0)), mesh: Some(Cube))]),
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
    let grove = editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == "Grove")
        .unwrap()
        .entity;
    (dir, editor, grove)
}

/// The volume as the scene has it now (rewriting its children spawns it again).
fn volume(editor: &Editor) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == "Grove")
        .unwrap()
        .entity
}

fn grove_desc(editor: &Editor) -> EntityDesc {
    editor.document().entities[0].clone()
}

fn generated(desc: &EntityDesc) -> Vec<&EntityDesc> {
    desc.children
        .iter()
        .filter(|c| c.name.as_deref().and_then(key_of_name).is_some())
        .collect()
}

fn child_named(editor: &Editor, parent: Entity, name: &str) -> Entity {
    editor
        .children_of(parent)
        .into_iter()
        .find(|&e| editor.description(e).and_then(|d| d.name).as_deref() == Some(name))
        .unwrap()
}

#[test]
fn hand_edits_to_generated_output_survive_regeneration() {
    let (dir, mut editor, grove) = stage("procedural_edits");
    assert_eq!(editor.procedural_volumes(), vec![grove]);
    let first = editor.regenerate_procedural(volume(&editor)).unwrap();
    assert!(first.instances > 20, "{first:?}");
    assert_eq!(first.edits, 0);
    let desc = grove_desc(&editor);
    let made = generated(&desc);
    assert_eq!(made.len(), first.instances);
    // The author's own child is kept, first.
    assert_eq!(desc.children[0].name.as_deref(), Some("Bench"));
    // Everything is inside the box, relative to the volume.
    assert!(made.iter().all(|c| c.transform.translation[0].abs() <= 24.0
        && c.transform.translation[2].abs() <= 24.0
        && c.prefab.as_deref() == Some("prefabs/tree.prefab.ron")));

    // Regenerating unchanged writes the same children.
    let again = editor.regenerate_procedural(volume(&editor)).unwrap();
    assert_eq!(again.hash, first.hash);
    assert_eq!(grove_desc(&editor), desc);

    // Move one tree, delete another.
    let (moved_name, deleted_name) = (made[0].name.clone().unwrap(), made[1].name.clone().unwrap());
    let moved = child_named(&editor, volume(&editor), &moved_name);
    let mut transform = editor.transform(moved).unwrap();
    transform.translation = ackee_engine::core::math::Vec3::new(-3.0, 0.5, 7.0);
    editor.set_transform(moved, transform, None).unwrap();
    let deleted = child_named(&editor, volume(&editor), &deleted_name);
    editor.delete(deleted).unwrap();

    // Change the graph (a denser scatter) and regenerate: the edits are harvested and kept.
    std::fs::write(
        dir.join("pcg/grove.pcg.ron"),
        GROVE.replace(
            "Transform(yaw: (0.0, 360.0), scale: (0.8, 1.2))",
            "Transform(yaw: (0.0, 360.0), scale: (1.0, 1.5))",
        ),
    )
    .unwrap();
    let after = editor.regenerate_procedural(volume(&editor)).unwrap();
    assert_ne!(after.hash, first.hash, "the graph changed");
    assert_eq!(after.edits, 2, "{after:?}");
    let desc = grove_desc(&editor);
    let section = desc.procedural.as_ref().unwrap();
    let moved_key = key_of_name(&moved_name).unwrap();
    let deleted_key = key_of_name(&deleted_name).unwrap();
    assert!(
        section
            .edits
            .contains(&ProceduralEdit::Removed(deleted_key))
    );
    assert!(section.edits.iter().any(|e| matches!(e,
        ProceduralEdit::Moved { key, translation, .. } if *key == moved_key && *translation == [-3.0, 0.5, 7.0])));
    let names: Vec<&str> = desc
        .children
        .iter()
        .filter_map(|c| c.name.as_deref())
        .collect();
    assert!(
        !names.contains(&deleted_name.as_str()),
        "the deleted tree stays deleted"
    );
    let moved_now = desc
        .children
        .iter()
        .find(|c| c.name.as_deref() == Some(moved_name.as_str()))
        .unwrap();
    assert_eq!(
        moved_now.transform.translation,
        [-3.0, 0.5, 7.0],
        "the moved tree stays moved"
    );
    assert_eq!(desc.children[0].name.as_deref(), Some("Bench"));
    // The rest took the new graph's scale.
    assert!(
        generated(&desc)
            .iter()
            .filter(|c| c.name.as_deref() != Some(moved_name.as_str()))
            .all(|c| c.transform.scale[0] >= 1.0 - 1e-5)
    );
    assert_eq!(generated(&desc).len(), first.instances - 1);

    // A new seed moves every tree: the edits' points are gone, but the edits are kept for when
    // the seed comes back, which restores them.
    let set_seed = |editor: &mut Editor, seed: u32| {
        editor
            .modify(volume(editor), "seed", None, |d| {
                d.procedural.as_mut().unwrap().seed = Some(seed)
            })
            .unwrap();
    };
    set_seed(&mut editor, 99);
    let reseeded = editor.regenerate_procedural(volume(&editor)).unwrap();
    assert_eq!(reseeded.orphaned, 2);
    set_seed(&mut editor, 7);
    let back = editor.regenerate_procedural(volume(&editor)).unwrap();
    assert_eq!(back.orphaned, 0);
    let desc = grove_desc(&editor);
    assert!(
        desc.children
            .iter()
            .any(|c| c.name.as_deref() == Some(moved_name.as_str())
                && c.transform.translation == [-3.0, 0.5, 7.0])
    );
    assert!(
        !desc
            .children
            .iter()
            .any(|c| c.name.as_deref() == Some(deleted_name.as_str()))
    );

    // One undo step per regeneration.
    editor.undo().unwrap();
    editor.undo().unwrap();
    assert_eq!(
        grove_desc(&editor).procedural.unwrap().seed,
        Some(99),
        "undone back to the reseeded generation"
    );

    // Forgetting the edits puts back what the graph makes, at once and as one step.
    set_seed(&mut editor, 7);
    let plain = editor
        .clear_procedural_edits(volume(&editor))
        .unwrap()
        .unwrap();
    assert_eq!(plain.edits, 0);
    assert_eq!(plain.instances, first.instances);
    assert!(grove_desc(&editor).procedural.unwrap().edits.is_empty());
    let names: Vec<String> = grove_desc(&editor)
        .children
        .iter()
        .filter_map(|c| c.name.clone())
        .collect();
    assert!(names.contains(&deleted_name), "the deleted tree is back");
    let again = editor.regenerate_procedural(volume(&editor)).unwrap();
    assert_eq!(again.edits, 0, "and nothing is harvested from it");
}

#[test]
fn a_live_volume_regenerates_when_its_graph_or_box_changes() {
    let (dir, mut editor, _) = stage("procedural_live");
    editor
        .modify(volume(&editor), "live", None, |d| {
            d.procedural.as_mut().unwrap().live = true
        })
        .unwrap();
    let first = editor.update_live_procedural();
    assert_eq!(first.len(), 1);
    let count = first[0].1.as_ref().unwrap().instances;
    // Nothing changed: nothing regenerated.
    assert!(editor.update_live_procedural().is_empty());
    // A larger box regenerates, with more trees.
    editor
        .modify(volume(&editor), "box", None, |d| {
            d.procedural.as_mut().unwrap().half_extents = [40.0, 10.0, 40.0]
        })
        .unwrap();
    let grown = editor.update_live_procedural();
    assert!(grown[0].1.as_ref().unwrap().instances > count);
    // Editing the graph file regenerates.
    std::fs::write(
        dir.join("pcg/grove.pcg.ron"),
        GROVE.replace("radius: 5.0", "radius: 9.25"),
    )
    .unwrap();
    // File times can be coarse: make sure the size differs too.
    let sparse = editor.update_live_procedural();
    assert_eq!(sparse.len(), 1);
    assert!(sparse[0].1.as_ref().unwrap().instances < grown[0].1.as_ref().unwrap().instances);
    // A broken graph is reported once, not every frame.
    std::fs::write(dir.join("pcg/grove.pcg.ron"), "(nodes: [").unwrap();
    let broken = editor.update_live_procedural();
    assert!(broken[0].1.is_err());
    assert!(editor.update_live_procedural().is_empty());
}
