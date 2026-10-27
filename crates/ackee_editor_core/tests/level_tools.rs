//! The level-editing tools on the demo level: the entity clipboard, selecting by rule and by
//! rectangle, hiding and locking, snapping to the floor, and moving several entities as one.

use std::path::{Path, PathBuf};

use ackee_editor_core::picking::Ray;
use ackee_editor_core::{Editor, EditorOptions, Matching, Preset};
use ackee_engine::core::math::{Vec2, Vec3};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::scene::Transform;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A private copy of the demo assets (and, for the tests that need a project, demo_graph
/// beside them).
fn scratch(name: &str) -> PathBuf {
    let dir = root()
        .join("target/ackee-test-scratch/level_tools")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("demo_assets/level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

fn names(editor: &Editor, entities: &[Entity]) -> Vec<String> {
    let rows = editor.hierarchy();
    entities
        .iter()
        .map(|e| {
            rows.iter()
                .find(|r| r.entity == *e)
                .map(|r| r.label.clone())
                .unwrap_or_default()
        })
        .collect()
}

fn position(editor: &Editor, name: &str) -> Vec3 {
    editor
        .world_transform(find(editor, name))
        .unwrap()
        .translation
}

#[test]
fn copy_cut_and_paste_entities() {
    let dir = scratch("clipboard");
    let mut editor = open(&dir);
    let count = editor.document().entities.len();

    editor.set_selection(vec![find(&editor, "Crate1"), find(&editor, "Crate4")]);
    let text = editor.copy_selection().unwrap().expect("something to copy");
    assert!(Editor::is_entity_clipboard(&text));

    let pasted = editor.paste(&text, None).unwrap();
    assert_eq!(
        names(&editor, &pasted),
        ["Crate1 (2)", "Crate4 (2)"],
        "copies get names of their own"
    );
    assert_eq!(editor.selected(), pasted, "the copies are selected");
    assert_eq!(editor.document().entities.len(), count + 2);
    assert!(
        position(&editor, "Crate1 (2)").abs_diff_eq(position(&editor, "Crate1"), 1e-5),
        "without a point, copies land where they were copied from"
    );
    let ids: Vec<_> = pasted
        .iter()
        .map(|&e| editor.saved_scene_id(e).unwrap())
        .collect();
    assert!(
        ids.iter()
            .all(|id| Some(*id) != editor.saved_scene_id(find(&editor, "Crate1"))),
        "copies get fresh ids"
    );
    editor.undo().unwrap();
    assert_eq!(
        editor.document().entities.len(),
        count,
        "one undo step takes the whole paste back"
    );

    // Paste Here: the middle of the pasted entities goes to the point.
    let at = Vec3::new(10.0, 2.0, -4.0);
    let pasted = editor.paste(&text, Some(at)).unwrap();
    let middle = pasted
        .iter()
        .map(|&e| editor.world_transform(e).unwrap().translation)
        .sum::<Vec3>()
        / 2.0;
    assert!(middle.abs_diff_eq(at, 1e-4), "{middle} vs {at}");
    editor.undo().unwrap();

    // Cut is a copy and a delete, undone as one step.
    editor.set_selection(vec![find(&editor, "Crate2")]);
    let cut = editor.cut_selection().unwrap().expect("something to cut");
    assert!(editor.hierarchy().iter().all(|row| row.label != "Crate2"));
    assert_eq!(editor.history().undo_label(), Some("Cut"));
    editor.undo().unwrap();
    assert!(editor.hierarchy().iter().any(|row| row.label == "Crate2"));
    let pasted = editor.paste(&cut, None).unwrap();
    assert_eq!(names(&editor, &pasted), ["Crate2 (2)"]);

    assert!(
        editor.paste("just some words", None).is_err(),
        "text that isn't entities is refused"
    );
}

#[test]
fn a_copied_child_pastes_where_it_was_in_the_world() {
    let dir = scratch("clipboard_child");
    let mut editor = open(&dir);
    let parent = editor.create(Preset::Empty.entity(), "Create").unwrap();
    editor
        .set_transform(
            parent,
            Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
            None,
        )
        .unwrap();
    let parent = editor.selection().unwrap();
    let mut child = Preset::Cube.entity();
    child.transform.translation = [0.0, 2.0, 0.0];
    editor.create_in(Some(parent), child, "Create").unwrap();
    let text = editor.copy_selection().unwrap().unwrap();
    let pasted = editor.paste(&text, None).unwrap();
    assert_eq!(editor.parent_of(pasted[0]), None, "pasted at the top level");
    assert!(
        editor
            .world_transform(pasted[0])
            .unwrap()
            .translation
            .abs_diff_eq(Vec3::new(3.0, 2.0, 0.0), 1e-4)
    );
}

#[test]
fn selecting_by_rule() {
    let dir = scratch("select");
    let mut editor = open(&dir);
    let authored = editor
        .hierarchy()
        .iter()
        .filter(|r| r.path.is_some())
        .count();

    editor.select_all();
    assert_eq!(editor.selected().len(), authored);
    editor.invert_selection();
    assert!(editor.selected().is_empty());

    editor.select(Some(find(&editor, "Crate2")));
    editor.invert_selection();
    assert_eq!(editor.selected().len(), authored - 1);
    assert!(!editor.is_selected(find(&editor, "Crate2")));

    let crate1 = find(&editor, "Crate1");
    editor.select(Some(crate1));
    editor.select_matching(Matching::Prefab);
    assert_eq!(
        names(&editor, &editor.selected()),
        ["Crate2", "Crate3", "Crate4", "Crate1"],
        "every crate, the clicked one still primary"
    );
    assert_eq!(editor.selection(), Some(crate1));

    editor.select(Some(find(&editor, "WallNorth")));
    editor.select_matching(Matching::Mesh);
    let walls = names(&editor, &editor.selected());
    assert!(walls.contains(&"WallSouth".to_owned()) && walls.contains(&"Step1".to_owned()));
    assert!(!walls.contains(&"Crate1".to_owned()), "{walls:?}");

    editor.select(Some(find(&editor, "Sun")));
    editor.select_matching(Matching::Kind);
    assert_eq!(names(&editor, &editor.selected()), ["Sun"]);

    // Children: an empty with two cubes.
    let parent = editor.create(Preset::Empty.entity(), "Create").unwrap();
    let a = editor
        .create_in(Some(parent), Preset::Cube.entity(), "Create")
        .unwrap();
    let parent = editor.parent_of(a).unwrap();
    let b = editor
        .create_in(Some(parent), Preset::Cube.entity(), "Create")
        .unwrap();
    let parent = editor.parent_of(b).unwrap();
    editor.select(Some(parent));
    editor.select_children(false);
    assert_eq!(editor.selected().len(), 2);
    editor.select_parents();
    assert_eq!(editor.selected(), [parent]);
}

#[test]
fn hidden_and_locked_entities() {
    let dir = scratch("hide");
    let mut editor = open(&dir);
    let crate1 = find(&editor, "Crate1");
    let from_above = |editor: &Editor| Ray {
        origin: position(editor, "Crate1") + Vec3::Y * 10.0,
        direction: Vec3::NEG_Y,
    };
    let ray = from_above(&editor);
    assert_eq!(editor.pick(&ray), Some(crate1));

    editor.select(Some(crate1));
    editor.hide_selection();
    assert!(editor.is_hidden(crate1));
    assert!(
        editor.selected().is_empty(),
        "hidden entities leave the selection"
    );
    assert!(editor.hidden_entities().contains(&crate1));
    assert_ne!(
        editor.pick(&ray),
        Some(crate1),
        "hidden entities can't be picked"
    );
    editor.select_all();
    assert!(!editor.is_selected(crate1), "or selected all at once");
    editor.show_all();
    assert!(!editor.is_hidden(crate1));

    // Show Only Selected.
    editor.select(Some(find(&editor, "Crate3")));
    editor.isolate_selection();
    let crate3 = find(&editor, "Crate3");
    assert!(!editor.is_hidden(crate3));
    assert!(editor.is_hidden(find(&editor, "Crate1")));
    assert!(editor.is_hidden(find(&editor, "Floor")));
    editor.show_all();

    // Locked: selectable in the hierarchy, not by clicking, and not moved by the tools.
    editor.select(Some(crate1));
    editor.toggle_lock_selection();
    assert!(editor.is_locked(crate1));
    assert_ne!(editor.pick(&ray), Some(crate1));
    assert!(editor.movable_selection().is_empty());
    editor.toggle_lock_selection();
    assert!(!editor.is_locked(crate1));
    assert_eq!(editor.movable_selection(), [crate1]);
}

#[test]
fn hidden_entities_are_kept_with_the_project() {
    let dir = scratch("hide_project");
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let project = dir.join("demo_graph");
    let open = || {
        Editor::new(
            World::new(),
            EditorOptions {
                project: Some(project.clone()),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"))
    };
    let mut editor = open();
    editor.select(Some(find(&editor, "WallNorth")));
    editor.hide_selection();
    editor.select(Some(find(&editor, "Crate1")));
    editor.toggle_lock_selection();
    let file = ackee_editor_core::graph_debug::UserFile::load(&project);
    assert_eq!(
        file.scenes.keys().collect::<Vec<_>>(),
        ["../demo_assets/level.ron"]
    );
    drop(editor);

    let mut editor = open();
    assert!(editor.is_hidden(find(&editor, "WallNorth")));
    assert!(editor.is_locked(find(&editor, "Crate1")));
    editor.show_all();
    editor.unlock_all();
    assert!(
        ackee_editor_core::graph_debug::UserFile::load(&project)
            .scenes
            .is_empty(),
        "nothing hidden or locked leaves nothing behind"
    );
}

#[test]
fn snapping_to_the_floor() {
    let dir = scratch("floor");
    let mut editor = open(&dir);
    // Lift two crates into the air; the one over Crate1 lands on top of it.
    for (name, at) in [
        ("Crate4", Vec3::new(-3.0, 6.0, 2.0)),
        ("Crate3", Vec3::new(4.0, 9.0, 3.0)),
    ] {
        let entity = find(&editor, name);
        let world = editor.world_transform(entity).unwrap();
        editor
            .set_world_transform(
                entity,
                Transform {
                    translation: at,
                    ..world
                },
                None,
            )
            .unwrap();
    }
    editor.set_selection(vec![find(&editor, "Crate4"), find(&editor, "Crate3")]);
    assert_eq!(editor.snap_selection_to_floor().unwrap(), 2);
    // The floor plane's pickable box is a couple of centimetres thick.
    let crate4 = position(&editor, "Crate4");
    assert!((crate4.y - 0.5).abs() < 0.02, "on the floor: {crate4}");
    let crate3 = position(&editor, "Crate3");
    assert!(
        (crate3.y - 1.5).abs() < 0.02,
        "on the crate below it: {crate3}"
    );
    assert_eq!(editor.history().undo_label(), Some("Snap to Floor"));
    editor.undo().unwrap();
    assert!((position(&editor, "Crate4").y - 6.0).abs() < 1e-4);
    assert!((position(&editor, "Crate3").y - 9.0).abs() < 1e-4);
}

#[test]
fn moving_several_entities_as_one() {
    let dir = scratch("group_move");
    let mut editor = open(&dir);
    let (crate1, crate2) = (find(&editor, "Crate1"), find(&editor, "Crate2"));
    let before = [position(&editor, "Crate1"), position(&editor, "Crate2")];
    editor.set_selection(vec![crate1, crate2]);
    assert_eq!(editor.movable_selection(), [crate1, crate2]);

    // Two steps of one drag: the primary (Crate2) moves 1 m, then 1 m more.
    for _ in 0..2 {
        let from = editor.world_transform(editor.selection().unwrap()).unwrap();
        let to = Transform {
            translation: from.translation + Vec3::X,
            ..from
        };
        editor
            .transform_selection(&from, &to, Some("gizmo".into()))
            .unwrap();
    }
    editor.end_interaction();
    assert!(position(&editor, "Crate1").abs_diff_eq(before[0] + Vec3::X * 2.0, 1e-4));
    assert!(position(&editor, "Crate2").abs_diff_eq(before[1] + Vec3::X * 2.0, 1e-4));

    // Rotating turns the group around the primary entity.
    let from = editor.world_transform(find(&editor, "Crate2")).unwrap();
    let to = Transform {
        rotation: ackee_engine::core::math::Quat::from_rotation_y(std::f32::consts::PI),
        ..from
    };
    editor.transform_selection(&from, &to, None).unwrap();
    let pivot = position(&editor, "Crate2");
    let swung = position(&editor, "Crate1");
    let expected = pivot - (before[0] + Vec3::X * 2.0 - pivot);
    assert!(
        Vec2::new(swung.x, swung.z).abs_diff_eq(Vec2::new(expected.x, expected.z), 1e-3),
        "{swung} vs {expected}"
    );

    editor.undo().unwrap();
    editor.undo().unwrap();
    assert!(
        position(&editor, "Crate1").abs_diff_eq(before[0], 1e-4),
        "the drag was one undo step for both crates"
    );
    assert!(position(&editor, "Crate2").abs_diff_eq(before[1], 1e-4));
}

#[test]
fn selecting_in_a_rectangle() {
    let dir = scratch("marquee");
    let mut editor = open(&dir);
    let aspect = 16.0 / 9.0;
    let everything = editor.entities_in_rect(aspect, Vec2::ZERO, Vec2::ONE);
    assert!(everything.contains(&find(&editor, "Crate1")));

    let crate1 = position(&editor, "Crate1");
    let at = editor.camera.project(crate1, aspect).unwrap();
    let around = editor.entities_in_rect(aspect, at + Vec2::splat(0.01), at - Vec2::splat(0.01));
    assert_eq!(names(&editor, &around), ["Crate1"]);

    editor.select(Some(find(&editor, "Crate1")));
    editor.toggle_lock_selection();
    assert!(
        editor
            .entities_in_rect(aspect, at - Vec2::splat(0.01), at + Vec2::splat(0.01))
            .is_empty(),
        "locked entities aren't picked by the rectangle either"
    );
}

#[test]
fn bookmarks_and_snapping_to_the_view() {
    let dir = scratch("bookmarks");
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let project = dir.join("demo_graph");
    let open = || {
        Editor::new(
            World::new(),
            EditorOptions {
                project: Some(project.clone()),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"))
    };
    let mut editor = open();
    editor.camera.focus = Vec3::new(3.0, 1.0, -2.0);
    editor.camera.yaw = 0.7;
    editor.camera.distance = 12.0;
    let saved = editor.camera;
    editor.set_bookmark(3);
    editor.camera.focus = Vec3::ZERO;
    assert!(editor.recall_bookmark(3));
    assert_eq!(editor.camera.focus, saved.focus);
    assert!(!editor.recall_bookmark(4), "nothing saved under 4");
    drop(editor);

    // Bookmarks are kept with the scene, like hidden entities.
    let mut editor = open();
    assert_eq!(editor.bookmarks(), [3]);
    assert!(editor.recall_bookmark(3));
    assert!((editor.camera.yaw - 0.7).abs() < 1e-6);

    // Snap Object to View, and back.
    let camera = find(&editor, "Camera");
    editor.move_entity_to_view(camera, None).unwrap();
    let view = editor.camera.transform();
    let moved = editor.world_transform(camera).unwrap();
    assert!(moved.translation.abs_diff_eq(view.translation, 1e-4));
    assert_eq!(editor.history().undo_label(), Some("Snap to View"));
    editor.camera.focus = Vec3::new(50.0, 0.0, 0.0);
    assert!(editor.view_from_entity(camera));
    assert!(
        editor
            .camera
            .transform()
            .translation
            .abs_diff_eq(moved.translation, 1e-3)
    );
    editor.clear_bookmark(3);
    assert!(editor.bookmarks().is_empty());
}

#[test]
fn editing_several_entities_at_once() {
    use ackee_engine::scene::format::PointLightDesc;

    let dir = scratch("multi_edit");
    let mut editor = open(&dir);
    let crates: Vec<Entity> = ["Crate1", "Crate2", "Crate4"]
        .iter()
        .map(|n| find(&editor, n))
        .collect();
    let before: Vec<Vec3> = crates
        .iter()
        .map(|&e| editor.world_transform(e).unwrap().translation)
        .collect();
    let primary = crates[0];
    let shown = editor.description(primary).unwrap();

    // The inspector moves the primary crate's X to 7 and gives it a point light.
    let mut edited = shown.clone();
    edited.transform.translation[0] = 7.0;
    edited.point_light = Some(PointLightDesc::default());
    editor
        .modify_many(primary, &shown, &edited, &crates[1..], "Inspector", None)
        .unwrap();
    for (i, name) in ["Crate1", "Crate2", "Crate4"].iter().enumerate() {
        let entity = find(&editor, name);
        let at = editor.world_transform(entity).unwrap().translation;
        assert!((at.x - 7.0).abs() < 1e-5, "{name}'s X follows: {at}");
        assert!(
            (at.y - before[i].y).abs() < 1e-5 && (at.z - before[i].z).abs() < 1e-5,
            "{name}'s Y and Z stay: {at} vs {}",
            before[i]
        );
        assert!(
            editor.description(entity).unwrap().point_light.is_some(),
            "{name} has the light too"
        );
        assert_eq!(
            editor.description(entity).unwrap().name.as_deref(),
            Some(*name),
            "names are each entity's own"
        );
    }
    editor.undo().unwrap();
    for (i, name) in ["Crate1", "Crate2", "Crate4"].iter().enumerate() {
        let entity = find(&editor, name);
        assert!(
            editor
                .world_transform(entity)
                .unwrap()
                .translation
                .abs_diff_eq(before[i], 1e-5),
            "one undo step puts {name} back"
        );
        assert!(editor.description(entity).unwrap().point_light.is_none());
    }
}

#[test]
fn content_browser_file_operations() {
    use ackee_editor_core::asset_ops;

    let dir = scratch("asset_ops");
    let mut editor = open(&dir);
    let root = dir.join("demo_assets");

    let found = asset_ops::search(&root, "CRATE", 10);
    assert!(
        found.iter().any(|e| e.path.ends_with("prefabs/crate.ron")),
        "{found:?}"
    );
    assert!(asset_ops::search(&root, "   ", 10).is_empty());

    // What refers to the crate prefab: the level on disk.
    let refs = asset_ops::references(&root, "prefabs/crate.ron");
    assert!(refs.iter().any(|p| p.ends_with("level.ron")), "{refs:?}");
    assert_eq!(editor.scene_references("prefabs/crate.ron"), 4);

    // Renaming it rewrites the open scene in memory (one undo step) and other files on disk.
    let renamed = editor
        .rename_asset(&root.join("prefabs/crate.ron"), "box.ron")
        .unwrap();
    assert!(renamed.path.ends_with("prefabs/box.ron") && renamed.path.exists());
    assert!(!root.join("prefabs/crate.ron").exists());
    assert_eq!(editor.scene_references("prefabs/box.ron"), 4);
    assert_eq!(editor.scene_references("prefabs/crate.ron"), 0);
    assert!(editor.is_dirty(), "the open scene changed and wants saving");
    assert_eq!(editor.history().undo_label(), Some("Rename Asset"));
    assert!(
        editor.hierarchy().iter().any(|r| r.label == "Crate1"),
        "the crates still resolve their prefab"
    );
    editor.save().unwrap();
    assert!(
        asset_ops::references(&root, "prefabs/box.ron")
            .iter()
            .any(|p| p.ends_with("level.ron"))
    );
    assert!(
        asset_ops::rename(&root, &renamed.path, "../escape.ron", &[]).is_err(),
        "names can't leave the folder"
    );

    let copy = asset_ops::duplicate(&renamed.path).unwrap();
    assert!(copy.ends_with("prefabs/box (2).ron"), "{copy:?}");
    let folder = asset_ops::new_folder(&root).unwrap();
    assert!(folder.ends_with("New Folder") && folder.is_dir());
    let again = asset_ops::new_folder(&root).unwrap();
    assert!(again.ends_with("New Folder (2)"));

    let trashed = asset_ops::move_to_trash(&root, &copy, &editor.trash_dir()).unwrap();
    assert!(!copy.exists() && trashed.exists());
    assert!(trashed.ends_with("prefabs/box (2).ron"));
}

#[test]
fn autosaves_are_written_and_recovered() {
    let dir = scratch("autosave");
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let project = dir.join("demo_graph");
    let open = || {
        Editor::new(
            World::new(),
            EditorOptions {
                project: Some(project.clone()),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"))
    };
    let mut editor = open();
    assert_eq!(
        editor.write_autosave().unwrap(),
        None,
        "nothing unsaved, nothing written"
    );
    let crate1 = find(&editor, "Crate1");
    editor.rename(crate1, "Renamed Crate").unwrap();
    // The scene file's time can be the same second as the autosave's on some file systems.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let written = editor.write_autosave().unwrap().expect("an autosave");
    assert!(written.starts_with(project.join(".ackee").join("autosave")));
    assert!(editor.is_dirty(), "autosaving doesn't save the scene");
    drop(editor);

    let mut editor = open();
    assert!(
        editor
            .hierarchy()
            .iter()
            .all(|r| r.label != "Renamed Crate")
    );
    let autosave = editor.newer_autosave().expect("newer than the scene file");
    editor.recover_autosave(&autosave).unwrap();
    assert!(
        editor
            .hierarchy()
            .iter()
            .any(|r| r.label == "Renamed Crate")
    );
    assert!(editor.is_dirty(), "recovered edits are unsaved edits");
    assert!(
        editor
            .scene_path()
            .unwrap()
            .ends_with("demo_assets/level.ron"),
        "the scene keeps its own file"
    );
    editor.save().unwrap();
    assert!(!editor.is_dirty());
    assert_eq!(
        editor.newer_autosave(),
        None,
        "saving makes the autosave old"
    );
}

#[test]
fn every_preset_can_be_placed() {
    let dir = scratch("presets");
    let mut editor = open(&dir);
    for preset in Preset::ALL {
        let entity = editor
            .create(preset.entity(), "Create")
            .unwrap_or_else(|e| panic!("{}: {e}", preset.label()));
        assert!(
            editor.description(entity).is_some(),
            "{} spawned",
            preset.label()
        );
        assert!(!preset.description().is_empty());
    }
}

#[test]
fn grouping_and_ungrouping() {
    let dir = scratch("groups");
    let mut editor = open(&dir);
    let names = ["Crate1", "Crate2", "Crate4"];
    let before: Vec<Vec3> = names.iter().map(|n| position(&editor, n)).collect();
    let count = editor.document().entities.len();
    editor.set_selection(names.iter().map(|n| find(&editor, n)).collect());

    let group = editor.group_selection().unwrap().expect("a group");
    assert_eq!(editor.selection(), Some(group));
    assert_eq!(editor.history().undo_label(), Some("Group"));
    assert_eq!(editor.children_of(group).len(), 3);
    assert_eq!(
        editor.document().entities.len(),
        count - 2,
        "three top-level entities became one"
    );
    for (name, at) in names.iter().zip(&before) {
        assert!(
            position(&editor, name).abs_diff_eq(*at, 1e-4),
            "{name} stays where it was"
        );
    }
    // The group sits under the middle of their bounds, on the floor.
    let pivot = editor.world_transform(group).unwrap().translation;
    assert!(pivot.y.abs() < 0.02, "{pivot}");

    // Moving the group moves them.
    let moved = ackee_engine::scene::Transform::from_translation(pivot + Vec3::X * 2.0);
    editor.set_world_transform(group, moved, None).unwrap();
    assert!(position(&editor, "Crate1").abs_diff_eq(before[0] + Vec3::X * 2.0, 1e-4));
    editor.undo().unwrap();

    let group = find(&editor, "Group");
    editor.select(Some(group));
    let freed = editor.ungroup_selection().unwrap();
    assert_eq!(freed.len(), 3);
    assert_eq!(editor.history().undo_label(), Some("Ungroup"));
    assert!(
        editor.hierarchy().iter().all(|r| r.label != "Group"),
        "the empty group is gone"
    );
    assert_eq!(editor.document().entities.len(), count);
    for (name, at) in names.iter().zip(&before) {
        assert!(position(&editor, name).abs_diff_eq(*at, 1e-4));
    }
    editor.undo().unwrap();
    assert!(editor.hierarchy().iter().any(|r| r.label == "Group"));
    editor.undo().unwrap();
    assert_eq!(
        editor.document().entities.len(),
        count,
        "one step undoes Group"
    );
}

#[test]
fn turning_a_selection_around_its_middle() {
    let dir = scratch("pivot");
    let mut editor = open(&dir);
    let (a, b) = (find(&editor, "Crate1"), find(&editor, "Crate2"));
    editor.set_selection(vec![a, b]);
    let bounds = editor.selection_bounds().unwrap();
    let middle = bounds.center();
    let (pa, pb) = (position(&editor, "Crate1"), position(&editor, "Crate2"));
    let from = ackee_engine::scene::Transform::from_translation(middle);
    let to = ackee_engine::scene::Transform {
        rotation: ackee_engine::core::math::Quat::from_rotation_y(std::f32::consts::PI),
        ..from
    };
    editor.transform_selection(&from, &to, None).unwrap();
    // Half a turn around the middle swaps them.
    assert!(position(&editor, "Crate1").abs_diff_eq(pb, 1e-3));
    assert!(position(&editor, "Crate2").abs_diff_eq(pa, 1e-3));
}

#[test]
fn surfaces_and_vertices_under_the_cursor() {
    let dir = scratch("surfaces");
    let mut editor = open(&dir);
    let crate1 = find(&editor, "Crate1");
    let top = position(&editor, "Crate1") + Vec3::Y * 5.0;
    let hit = editor
        .raycast_surface(
            &Ray {
                origin: top,
                direction: Vec3::NEG_Y,
            },
            &[],
        )
        .expect("the crate is below");
    assert_eq!(hit.entity, Some(crate1));
    assert!(
        (hit.point.y - 1.0).abs() < 1e-3,
        "its top face: {}",
        hit.point
    );
    assert!(hit.normal.abs_diff_eq(Vec3::Y, 1e-3));

    // Looking through the crate finds the floor.
    let floor = editor
        .raycast_surface(
            &Ray {
                origin: top,
                direction: Vec3::NEG_Y,
            },
            &[crate1],
        )
        .unwrap();
    assert_ne!(floor.entity, Some(crate1));
    assert!(floor.point.y.abs() < 0.02, "{}", floor.point);

    // A corner of the crate, found from its place on the screen.
    let aspect = 16.0 / 9.0;
    let camera = editor.camera;
    let corner = position(&editor, "Crate1") + Vec3::new(0.5, 0.5, 0.5);
    let at = camera
        .project(corner + Vec3::new(0.01, 0.0, 0.0), aspect)
        .unwrap();
    let vertex = editor
        .nearest_vertex(&camera, aspect, at, 0.02, &[])
        .expect("a vertex near there");
    assert!(vertex.abs_diff_eq(corner, 1e-3), "{vertex} vs {corner}");

    let edges = editor.wire_edges(crate1);
    assert!(edges.len() >= 12, "{} edges", edges.len());
}

#[test]
fn material_files_are_edited_as_undo_steps() {
    let dir = scratch("materials");
    let mut editor = open(&dir);
    let gold = dir.join("demo_assets/materials/gold.material.ron");
    let mut material = editor.load_material_file(&gold).unwrap();
    assert_eq!(material.metallic, 1.0);
    material.roughness = 0.7;
    editor.save_material_file(&gold, &material).unwrap();
    assert_eq!(editor.load_material_file(&gold).unwrap().roughness, 0.7);
    assert_eq!(
        editor.history().undo_label(),
        Some("Save gold.material.ron")
    );
    editor.undo().unwrap();
    assert_eq!(editor.load_material_file(&gold).unwrap().roughness, 0.25);

    let made = editor
        .new_material_file(&dir.join("demo_assets/materials"))
        .unwrap();
    assert!(made.ends_with("New Material.material.ron") && made.exists());
    assert_eq!(editor.history().undo_label(), Some("New Material"));
    editor.undo().unwrap();
    assert!(!made.exists(), "undo takes the new file away");

    // A preview without a GPU still takes a material; it just draws nothing.
    let mut preview = editor.material_preview();
    preview.show(
        &material,
        ackee_editor_core::material_editor::PreviewShape::Cube,
    );
    preview.render(64).unwrap();
}

/// Phase 41f: particles files are made, edited and saved as undo steps; an entity's emitter
/// is set as one; and the preview plays, scrubs and follows an edit, sub-emitters from their
/// files included.
#[test]
fn particle_files_and_emitters_are_edited_and_previewed() {
    use ackee_editor_core::curves;
    use ackee_engine::scene::format::{SubEmitterDesc, SubEmitterEvent};
    let dir = scratch("particles");
    let mut editor = open(&dir);
    let folder = dir.join("demo_assets");
    let made = editor.new_particles_file(&folder).unwrap();
    assert!(made.ends_with("New Particles.particles.ron"));
    assert_eq!(editor.history().undo_label(), Some("New Particles"));
    let mut desc = editor.load_particles_file(&made).unwrap();
    assert_eq!(desc, Default::default());

    // A spark file, fired by the new emitter's deaths.
    let spark = folder.join("spark.particles.ron");
    let mut spark_desc = editor.load_particles_file(&made).unwrap();
    spark_desc.emitting = false;
    spark_desc.burst = 0;
    spark_desc.lifetime = [0.3, 0.3];
    editor.save_particles_file(&spark, &spark_desc).unwrap();
    desc.lifetime = [0.4, 0.4];
    desc.rate = 20.0;
    desc.size_curve = Some(curves::line(0.2, 0.0));
    curves::split_at(desc.size_curve.as_mut().unwrap(), 0.5);
    desc.sub_emitters = vec![SubEmitterDesc {
        on: SubEmitterEvent::Death,
        particles: "spark.particles.ron".into(),
        count: 3,
        inherit_velocity: 0.0,
    }];
    editor.save_particles_file(&made, &desc).unwrap();
    assert_eq!(editor.load_particles_file(&made).unwrap(), desc);
    assert_eq!(
        editor.history().undo_label(),
        Some("Save New Particles.particles.ron")
    );

    // The preview: sparks appear once the first particles die, and scrubbing back to the
    // same time shows the same particles.
    let mut preview = editor.particle_preview(&desc);
    preview.looping = false;
    for _ in 0..36 {
        preview.advance(1.0 / 60.0);
    }
    let sparks: usize = preview
        .emitter()
        .children
        .iter()
        .map(|(_, c)| c.particles.len())
        .sum();
    assert!(sparks > 0, "deaths fired the spark file");
    let at = preview.time();
    let shown = preview.particles();
    preview.seek(0.0);
    preview.seek(at);
    assert_eq!(preview.particles(), shown);
    assert!(preview.bounds().is_some());

    // Undo puts the file back the way it was made.
    editor.undo().unwrap();
    assert_eq!(
        editor.load_particles_file(&made).unwrap(),
        ackee_engine::scene::format::ParticlesDesc::default()
    );

    // An entity's emitter, set and undone. An edit spawns the entity again, so it is found
    // by name after each.
    let floor = find(&editor, "Floor");
    editor.set_particles(floor, &desc).unwrap();
    let floor = find(&editor, "Floor");
    assert_eq!(
        editor.description(floor).and_then(|d| d.particles),
        Some(desc.clone())
    );
    editor.undo().unwrap();
    let floor = find(&editor, "Floor");
    assert_eq!(editor.description(floor).and_then(|d| d.particles), None);
}

/// Phase 42c: a sequence's edits undo and redo through the editor's history; scrubbing shows
/// the sequence in the world and changes neither the scene's descriptions, the saved files
/// nor the history, and ending it puts the world back.
#[test]
fn sequences_edit_as_undo_steps_and_scrubbing_saves_nothing() {
    use ackee_editor_core::sequencer::{SequenceScrub, set_key};
    use ackee_engine::scene::format::{PropertyLiteral, PropertyTrack};
    let dir = scratch("sequences");
    let mut editor = open(&dir);
    let folder = dir.join("demo_assets");
    let path = editor.new_sequence_file(&folder).unwrap();
    assert!(path.ends_with("New Sequence.sequence.ron"));
    let floor = find(&editor, "Floor");
    let target = editor.sequence_path(floor).unwrap();
    assert_eq!(target, "Floor");
    let start = editor.world().get::<Transform>(floor).unwrap().translation;

    // A track on the floor's position, keyed from the world at 0 and by hand at 2 s.
    editor
        .edit_sequence(&path, "Add Track", |desc| {
            desc.properties.push(PropertyTrack {
                target: target.clone(),
                component: "Transform".into(),
                field: "translation".into(),
                keys: Vec::new(),
                window: None,
            });
            Ok(())
        })
        .unwrap();
    editor.key_from_world(&path, 0, 0.0).unwrap();
    let raised = start + Vec3::new(0.0, 4.0, 0.0);
    let desc = editor
        .edit_sequence(&path, "Key", |desc| {
            set_key(
                &mut desc.properties[0],
                2.0,
                PropertyLiteral::Vector(raised.to_array().map(f64::from).to_vec()),
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(desc.properties[0].keys.len(), 2);
    assert_eq!(editor.history().undo_label(), Some("Key"));
    editor.undo().unwrap();
    assert_eq!(
        editor.load_sequence_file(&path).unwrap().properties[0]
            .keys
            .len(),
        1
    );
    editor.redo().unwrap();
    let desc = editor.load_sequence_file(&path).unwrap();
    assert_eq!(desc.properties[0].keys.len(), 2);

    // Scrubbing to 1 s raises the floor half way, in the world only.
    let scene_file = std::fs::read_to_string(dir.join("demo_assets/level.ron")).unwrap();
    let described = editor.description(floor);
    let undo = editor.history().undo_label().map(str::to_owned);
    let dirty = editor.is_dirty();
    let mut scrub = SequenceScrub::default();
    editor.scrub_sequence(&mut scrub, &desc, 1.0);
    let shown = editor.world().get::<Transform>(floor).unwrap().translation;
    assert!(
        (shown - (start + Vec3::new(0.0, 2.0, 0.0))).length() < 1e-4,
        "{shown}"
    );
    editor.scrub_sequence(&mut scrub, &desc, 2.0);
    assert!((editor.world().get::<Transform>(floor).unwrap().translation - raised).length() < 1e-4);
    assert_eq!(
        editor.description(floor),
        described,
        "the description is untouched"
    );
    assert_eq!(
        editor.history().undo_label().map(str::to_owned),
        undo,
        "no step is made"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("demo_assets/level.ron")).unwrap(),
        scene_file,
        "the scene file is untouched"
    );
    assert_eq!(
        editor.is_dirty(),
        dirty,
        "the scene is no more edited than it was"
    );
    editor.end_scrub(&mut scrub);
    assert!(!scrub.is_active());
    assert_eq!(
        editor.world().get::<Transform>(floor).unwrap().translation,
        start
    );
}

/// A scene `world.ron` with two sub-levels whose files both have entities 1 and 2.
fn scene_with_sub_levels(name: &str) -> PathBuf {
    use ackee_engine::scene::format::{EntityDesc, SceneFile, SubLevelDesc};
    let dir = root()
        .join("target/ackee-test-scratch/level_tools")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("levels")).unwrap();
    let entity = |id: u64, name: &str| EntityDesc {
        id: Some(id),
        name: Some(name.into()),
        ..Default::default()
    };
    SceneFile {
        entities: vec![entity(1, "Sky"), entity(2, "Player start")],
        sub_levels: vec![
            SubLevelDesc {
                path: "levels/town.ron".into(),
                loaded: true,
            },
            SubLevelDesc {
                path: "levels/forest.ron".into(),
                loaded: false,
            },
        ],
        ..Default::default()
    }
    .save(&dir.join("world.ron"))
    .unwrap();
    SceneFile {
        entities: vec![entity(1, "Inn"), entity(2, "Well")],
        ..Default::default()
    }
    .save(&dir.join("levels/town.ron"))
    .unwrap();
    SceneFile {
        entities: vec![entity(1, "Oak"), entity(2, "Hut")],
        ..Default::default()
    }
    .save(&dir.join("levels/forest.ron"))
    .unwrap();
    dir
}

fn open_scene(path: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(path.to_path_buf()),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn sub_levels_are_edited_together_and_saved_apart() {
    use ackee_engine::scene::format::SceneFile;
    let dir = scene_with_sub_levels("sub_levels");
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
    let names = |file: &str| -> Vec<(u64, String)> {
        SceneFile::load(&dir.join(file))
            .unwrap()
            .entities
            .iter()
            .map(|e| (e.id.unwrap(), e.name.clone().unwrap()))
            .collect()
    };
    let mut editor = open_scene(&dir.join("world.ron"));

    // Every level's entities are in the one outliner, each tagged with its level.
    let levels: Vec<(String, u32)> = editor
        .hierarchy()
        .into_iter()
        .map(|row| (row.label, row.level))
        .collect();
    assert_eq!(
        levels,
        [
            ("Sky".to_owned(), 0),
            ("Player start".to_owned(), 0),
            ("Inn".to_owned(), 1),
            ("Well".to_owned(), 1),
            ("Oak".to_owned(), 2),
            ("Hut".to_owned(), 2),
        ]
    );
    assert_eq!(editor.level_name(1), "town");
    assert_eq!(editor.level_name(2), "forest");
    // The files' entity 1s are three different entities.
    let ids: std::collections::BTreeSet<u64> = ["Sky", "Inn", "Oak"]
        .iter()
        .map(|n| editor.scene_id(find(&editor, n)).unwrap())
        .collect();
    assert_eq!(ids.len(), 3);

    // Saving without a change writes nothing.
    let before = (
        read("world.ron"),
        read("levels/town.ron"),
        read("levels/forest.ron"),
    );
    editor.save().unwrap();
    assert_eq!(
        (
            read("world.ron"),
            read("levels/town.ron"),
            read("levels/forest.ron")
        ),
        before
    );

    // Moving the well to the forest changes those two files, and only those.
    let well = find(&editor, "Well");
    editor.move_to_level(well, 2).unwrap();
    assert_eq!(editor.level_of(find(&editor, "Well")), Some(2));
    editor.save().unwrap();
    assert_eq!(read("world.ron"), before.0);
    assert_eq!(names("levels/town.ron"), [(1, "Inn".to_owned())]);
    // The well's id 2 is the forest's hut's: the well takes a free one.
    assert_eq!(
        names("levels/forest.ron"),
        [
            (3, "Well".to_owned()),
            (1, "Oak".to_owned()),
            (2, "Hut".to_owned())
        ]
    );

    // Undo takes it back to the town.
    editor.undo().unwrap();
    assert_eq!(editor.level_of(find(&editor, "Well")), Some(1));

    // New top-level entities go to the active level.
    editor.set_active_level(2).unwrap();
    let mushroom = editor
        .create(
            ackee_engine::scene::format::EntityDesc {
                name: Some("Mushroom".into()),
                ..Default::default()
            },
            "Create",
        )
        .unwrap();
    assert_eq!(editor.level_of(mushroom), Some(2));
    assert!(editor.set_active_level(3).is_err());
    editor.save().unwrap();
    assert_eq!(read("world.ron"), before.0);
    assert_eq!(names("levels/town.ron").len(), 2);
    let forest: Vec<String> = names("levels/forest.ron")
        .into_iter()
        .map(|(_, n)| n)
        .collect();
    assert_eq!(forest, ["Oak", "Hut", "Mushroom"]);

    // Opened again, the scene is what was saved.
    let editor = open_scene(&dir.join("world.ron"));
    assert_eq!(editor.hierarchy().len(), 7);
    assert_eq!(editor.level_of(find(&editor, "Mushroom")), Some(2));
}

/// Phase 81a and 81e: a curve track added for one channel of the floor's position, keyed from
/// the world and by hand, edits and undoes as steps of the file and scrubs through its curve;
/// a sub-sequence's track shows in a scrub of its parent; captions, shots and fades go on the
/// timeline, move and undo.
#[test]
fn cinematics_edit_as_undo_steps_and_scrub_through_curves_and_sub_sequences() {
    use ackee_editor_core::sequencer::{Moment, SequenceScrub, add_caption, add_shot, move_moment};
    use ackee_engine::scene::format::{CaptionKey, ShotDesc, SubSequenceKey};
    let dir = scratch("cinematics");
    let mut editor = open(&dir);
    let folder = dir.join("demo_assets");
    let path = editor.new_sequence_file(&folder).unwrap();
    let floor = find(&editor, "Floor");
    let target = editor.sequence_path(floor).unwrap();
    let start = editor.world().get::<Transform>(floor).unwrap().translation;

    // A channel that does not fit the field is refused; the y of the position is not.
    assert!(
        editor
            .add_curve_track(&path, &target, "Transform", "translation", Some(7))
            .is_err()
    );
    editor
        .add_curve_track(&path, &target, "Transform", "translation", Some(1))
        .unwrap();
    editor.key_curve_from_world(&path, 0, 0.0).unwrap();
    let desc = editor
        .edit_sequence(&path, "Key Curve", |desc| {
            desc.curves[0].curve.set_key(2.0, start.y + 4.0);
            Ok(())
        })
        .unwrap();
    assert_eq!(desc.curves[0].curve.keys.len(), 2);
    assert_eq!(desc.curves[0].curve.keys[0].value, start.y);
    editor.undo().unwrap();
    assert_eq!(
        editor.load_sequence_file(&path).unwrap().curves[0]
            .curve
            .keys
            .len(),
        1
    );
    editor.redo().unwrap();
    let desc = editor.load_sequence_file(&path).unwrap();

    // Scrubbed half way, the floor is where the curve says, x and z its own.
    let mut scrub = SequenceScrub::default();
    editor.scrub_sequence(&mut scrub, &desc, 1.0);
    let shown = editor.world().get::<Transform>(floor).unwrap().translation;
    let want = desc.curves[0].curve.evaluate(1.0);
    assert_eq!(shown.y, want);
    assert_eq!((shown.x, shown.z), (start.x, start.z));
    editor.end_scrub(&mut scrub);
    assert_eq!(
        editor.world().get::<Transform>(floor).unwrap().translation,
        start
    );

    // A parent playing that sequence from 3 s: scrubbed at 4 s, the floor is at the child's 1 s.
    let parent = folder.join("parent.sequence.ron");
    editor
        .save_sequence_file(&parent, &Default::default(), "New Sequence")
        .unwrap();
    let child = path
        .strip_prefix(&folder)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let parent_desc = editor
        .edit_sequence(&parent, "Add Sub-sequence", |desc| {
            desc.subsequences.push(SubSequenceKey {
                time: 3.0,
                sequence: child,
                start: 0.0,
                length: 0.0,
            });
            Ok(())
        })
        .unwrap();
    editor.scrub_sequence(&mut scrub, &parent_desc, 1.0);
    assert_eq!(
        editor.world().get::<Transform>(floor).unwrap().translation,
        start,
        "before the sub-sequence, nothing of it shows"
    );
    editor.scrub_sequence(&mut scrub, &parent_desc, 4.0);
    let shown = editor.world().get::<Transform>(floor).unwrap().translation;
    assert_eq!(shown.y, want);
    editor.end_scrub(&mut scrub);

    // Captions and shots on the timeline: added in time order, dragged, undone.
    let desc = editor
        .edit_sequence(&path, "Add", |desc| {
            add_shot(
                desc,
                ShotDesc {
                    name: "Wide".into(),
                    start: 0.0,
                    end: 2.0,
                    camera: "Camera".into(),
                },
            );
            add_caption(
                desc,
                CaptionKey {
                    time: 1.5,
                    speaker: Some("Ada".into()),
                    text: "Here.".into(),
                    seconds: 1.0,
                },
            );
            add_caption(
                desc,
                CaptionKey {
                    time: 0.5,
                    speaker: None,
                    text: "Wind.".into(),
                    seconds: 1.0,
                },
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(desc.captions[0].text, "Wind.");
    assert_eq!(desc.shot_at(1.0).unwrap().name, "Wide");
    let desc = editor
        .edit_sequence(&path, "Move", |desc| {
            assert_eq!(
                move_moment(desc, Moment::Caption(0), 2.5),
                Some(Moment::Caption(1))
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(desc.captions[1].text, "Wind.");
    assert_eq!(editor.history().undo_label(), Some("Move"));
    editor.undo().unwrap();
    let desc = editor.load_sequence_file(&path).unwrap();
    assert_eq!(desc.captions[0].text, "Wind.");
    assert_eq!(desc.captions[0].time, 0.5);
}
