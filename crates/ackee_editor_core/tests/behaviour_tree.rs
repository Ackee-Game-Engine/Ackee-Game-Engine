//! Phase 45a in the editor: a behaviour graph's tree edited node by node with undo, and the
//! running branch of an agent in play, which the tree panel highlights, read headless.

use std::path::PathBuf;
use std::time::Duration;

use ackee_editor_core::graph_editor::GraphDocument;
use ackee_editor_core::{Editor, EditorOptions, PlayState};
use ackee_engine::ecs::World;
use ackee_engine::graph::behaviour::{Decorator, Task, TreeNodeKind};
use ackee_engine::graph::{GraphAsset, NodeId};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

const TREE: &str = r#"(
    version: 1,
    kind: Behaviour,
    tree: (
        id: 1,
        kind: selector,
        children: [
            (id: 2, name: "Bark", kind: sequence, children: [
                (id: 3, kind: task(wait(0.1))),
                (id: 4, kind: task(external("bark"))),
            ]),
        ],
    ),
)"#;

fn project(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ai")).unwrap();
    std::fs::write(dir.join("ai/dog.behaviour.ron"), TREE).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("Camera"), camera: Some(())),
            (id: Some(2), name: Some("Dog"), behaviour: Some((tree: "ai/dog.behaviour.ron"))),
        ])"#,
    )
    .unwrap();
    dir
}

#[test]
fn the_tree_is_edited_node_by_node_with_undo() {
    let dir = project("behaviour_edit");
    let path = dir.join("ai/dog.behaviour.ron");
    let mut doc = GraphDocument::open(&path).unwrap();
    assert!(doc.is_behaviour());
    let added = doc
        .add_tree_node(Some(NodeId(1)), TreeNodeKind::Task(Task::Wait(2.0)))
        .unwrap();
    assert_eq!(added, NodeId(5), "a fresh id");
    doc.set_tree_node(added, |n| {
        n.name = "Rest".into();
        n.decorators.push(Decorator::Cooldown(3.0));
    })
    .unwrap();
    doc.move_tree_node(added, true).unwrap();
    let tree = doc.tree().unwrap();
    assert_eq!(tree.children[0].id, added, "moved before the bark");
    assert!(
        doc.add_tree_node(Some(NodeId(4)), TreeNodeKind::Selector)
            .is_err(),
        "a task has no children"
    );
    doc.remove_tree_node(NodeId(2)).unwrap();
    assert_eq!(doc.tree().unwrap().walk().len(), 2);
    // Each change was one undo step: undoing the removal and then the move puts the bark back
    // first, with the rest after it where it was added.
    assert!(doc.undo() && doc.undo());
    let ids: Vec<NodeId> = doc.tree().unwrap().children.iter().map(|n| n.id).collect();
    assert_eq!(ids, [NodeId(2), added]);
    // What is saved reads back the same.
    doc.save().unwrap();
    let saved = GraphAsset::load(&path).unwrap();
    assert_eq!(saved.tree.as_ref(), doc.tree());
    assert!(
        saved
            .validate()
            .iter()
            .all(|d| d.severity != ackee_engine::graph::Severity::Error)
    );
}

#[test]
fn the_running_branch_of_an_agent_in_play_is_read_headless() {
    let dir = project("behaviour_play");
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let path = dir.join("ai/dog.behaviour.ron");
    assert_eq!(editor.behaviour_graph_files(), vec![path.clone()]);
    editor.play();
    for _ in 0..30 {
        editor.update(Duration::from_millis(16));
    }
    assert_eq!(editor.state(), PlayState::Playing);
    let agents = editor.behaviour_agents(&path);
    assert_eq!(agents.len(), 1, "the dog runs the tree");
    // Waited out, now barking until gameplay finishes the bark.
    assert_eq!(
        editor.behaviour_branch(agents[0]),
        vec![NodeId(1), NodeId(2), NodeId(4)]
    );
    let trace = editor.behaviour_trace(agents[0]);
    assert_eq!(
        trace.first().map(|c| c.branch.clone()),
        Some(vec![NodeId(1), NodeId(2), NodeId(3)])
    );
    assert!(trace.len() >= 2);
    editor.stop();
    assert_eq!(editor.state(), PlayState::Editing);
}
