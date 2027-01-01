//! The editor, driven headless against the Phase 3 demo level: editing with undo, prefab
//! overrides, saving, play-in-editor, and inspecting C++ and Rust gameplay components.
//!
//! Gameplay modules are built like `ackee_engine`'s demo test does. The C++ parts are
//! skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use ackee_editor_core::picking::Ray;
use ackee_editor_core::{Editor, EditorOptions, PlayState, Preset};
use ackee_engine::core::math::{Quat, Vec3};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::reflect::{PropertyValue, TypeDesc};
use ackee_engine::scene::format::{PropertyLiteral, SceneFile};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A private copy of the demo assets.
fn demo_copy(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    dir.join("demo_assets")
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

fn rust_module() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target = root().join("target/ackee-test-modules/demo_rust");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "demo_rust", "--target-dir"])
            .arg(&target)
            .current_dir(root())
            .status()
            .unwrap();
        assert!(status.success(), "building demo_rust failed");
        target.join("debug").join(format!(
            "{}demo_rust{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
    })
    .clone()
}

fn cpp_module() -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let required = std::env::var_os("ACKEE_REQUIRE_CPP").is_some();
        if Command::new("cmake").arg("--version").output().is_err() {
            assert!(!required, "cmake is required for the C++ demo");
            eprintln!("skipping C++ parts: cmake not found");
            return None;
        }
        let build = root().join("target/ackee-test-modules/demo_cpp");
        // One CMake build of a directory at a time across processes (cargo-nextest runs each test as
        // a process of its own); whoever waited finds the build up to date.
        std::fs::create_dir_all(&build).unwrap();
        let lock = std::fs::File::create(build.with_extension("lock")).unwrap();
        lock.lock().unwrap();
        let ok = |cmd: &mut Command| cmd.status().is_ok_and(|s| s.success());
        let built = ok(Command::new("cmake")
            .arg("-S")
            .arg(root().join("samples/demo_cpp"))
            .arg("-B")
            .arg(&build))
            && ok(Command::new("cmake").arg("--build").arg(&build).args([
                "--config",
                "Debug",
                "--parallel",
            ]));
        assert!(built || !required, "building demo_cpp failed");
        built.then(|| {
            build
                .join("bin")
                .join(format!("demo_cpp{}", std::env::consts::DLL_SUFFIX))
        })
    })
    .clone()
}

fn open(assets: &Path, modules: Vec<PathBuf>) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(assets.join("level.ron")),
            modules,
            input_map: Some(assets.join("input.ron")),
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

fn index(editor: &Editor, name: &str) -> usize {
    editor.index_of(find(editor, name)).unwrap()
}

#[test]
fn edits_undo_redo_and_save() {
    let assets = demo_copy("edit");
    let mut original = SceneFile::load(&assets.join("level.ron")).unwrap();
    // The editor gives every entity an id when it opens a scene that lacks them.
    assert!(original.assign_missing_ids());
    let mut editor = open(&assets, Vec::new());
    assert_eq!(editor.document(), &original);
    assert!(!editor.is_dirty());
    assert_eq!(editor.hierarchy().len(), original.entities.len());

    // Move a prefab instance with a two-frame drag: one undo step.
    let crate1 = find(&editor, "Crate1");
    let start = editor.transform(crate1).unwrap();
    for x in [4.5, 6.0] {
        let moved = ackee_engine::scene::Transform {
            translation: Vec3::new(x, 0.5, 3.0),
            ..start
        };
        editor
            .set_transform(crate1, moved, Some("drag".into()))
            .unwrap();
    }
    editor.end_interaction();
    assert_eq!(
        editor.transform(crate1).unwrap().translation.x,
        6.0,
        "world follows the document"
    );
    let instance = &editor.document().entities[index(&editor, "Crate1")];
    assert_eq!(instance.transform.translation, [6.0, 0.5, 3.0]);
    assert_eq!(instance.prefab.as_deref(), Some("prefabs/crate.ron"));
    assert!(
        instance.mesh.is_none(),
        "the instance still inherits its mesh"
    );
    assert!(editor.is_dirty());
    assert_eq!(editor.history().undo_labels().count(), 1);

    // A material change on a prefab instance becomes an override.
    editor
        .modify(crate1, "Roughness", None, |desc| {
            desc.material.as_mut().unwrap().roughness = 0.1;
        })
        .unwrap();
    let instance = &editor.document().entities[index(&editor, "Crate1")];
    assert_eq!(instance.material.as_ref().unwrap().roughness, 0.1);
    assert_eq!(
        instance.material.as_ref().unwrap().base_color,
        [0.9, 0.75, 0.55, 1.0]
    );
    let crate1 = find(&editor, "Crate1");

    // Create, duplicate (unique names), delete.
    let cube = editor.create(Preset::Cube.entity(), "Create cube").unwrap();
    let copy = editor.duplicate(cube).unwrap();
    assert_eq!(
        editor
            .hierarchy()
            .iter()
            .filter(|r| r.label.starts_with("Cube"))
            .count(),
        2
    );
    assert_eq!(editor.selection(), Some(copy));
    assert!(editor.hierarchy().iter().any(|r| r.label == "Cube (2)"));
    let player_index = index(&editor, "Player");
    editor.delete(find(&editor, "Player")).unwrap();
    assert!(editor.hierarchy().iter().all(|r| r.label != "Player"));
    editor.undo().unwrap();
    assert_eq!(
        index(&editor, "Player"),
        player_index,
        "undo restores the position"
    );
    editor.redo().unwrap();
    editor.undo().unwrap();

    // Undo everything: back to the file as loaded.
    while editor.history().undo_label().is_some() {
        editor.undo().unwrap();
    }
    assert_eq!(editor.document(), &original);
    assert!(!editor.is_dirty(), "undoing all edits is the saved state");
    assert_eq!(
        editor
            .transform(find(&editor, "Crate1"))
            .unwrap()
            .translation
            .x,
        4.0
    );
    let _ = crate1;

    // Redo the move and save; the file round-trips.
    editor.redo().unwrap();
    let saved = editor.save().unwrap();
    assert!(!editor.is_dirty());
    let reloaded = SceneFile::load(&saved).unwrap();
    assert_eq!(&reloaded, editor.document());
    assert_eq!(reloaded.entities.len(), original.entities.len());

    let path = editor.save_as("copy").unwrap();
    assert_eq!(path, assets.join("copy.ron"));
    assert!(editor.save_as("../escape").is_err());
    assert!(editor.scene_title().starts_with("copy.ron"));
}

fn close(a: Vec3, b: Vec3) -> bool {
    a.abs_diff_eq(b, 1e-3)
}

fn row_of(editor: &Editor, entity: Entity) -> ackee_editor_core::HierarchyRow {
    editor
        .hierarchy()
        .into_iter()
        .find(|r| r.entity == entity)
        .expect("a hierarchy row")
}

#[test]
fn hierarchy_reparents_with_multi_selection_and_undo() {
    use ackee_editor_core::DropTarget;
    use ackee_engine::scene::format::{EntityDesc, TransformDesc};

    let assets = demo_copy("hierarchy");
    let mut editor = open(&assets, Vec::new());
    let original = editor.document().clone();
    let cube_at = |x: f32, y: f32| EntityDesc {
        transform: TransformDesc {
            translation: [x, y, 0.0],
            ..Default::default()
        },
        ..Preset::Cube.entity()
    };

    let parent = editor
        .create(
            EntityDesc {
                transform: TransformDesc {
                    translation: [2.0, 0.0, 0.0],
                    scale: [2.0; 3],
                    ..Default::default()
                },
                ..Preset::Empty.entity()
            },
            "Create parent",
        )
        .unwrap();
    let a = editor.create(cube_at(4.0, 1.0), "Create a").unwrap();
    let b = editor.create(cube_at(-2.0, 3.0), "Create b").unwrap();
    let before_reparent = editor.document().clone();
    let steps = editor.history().undo_labels().count();

    // Select both (Ctrl+click style) and drop them onto the parent.
    editor.select(Some(a));
    editor.toggle_selected(b);
    assert_eq!(editor.selected(), [a, b]);
    assert_eq!(editor.selection(), Some(b), "the last selected is primary");
    editor
        .reparent(&editor.selected(), DropTarget::Into(Some(parent)))
        .unwrap();
    assert_eq!(
        editor.history().undo_labels().count(),
        steps + 1,
        "one undo step"
    );
    assert_eq!(editor.history().undo_label(), Some("Reparent"));

    let parent_path = editor.path_of(parent).unwrap();
    assert_eq!(
        editor.path_of(a).unwrap(),
        [parent_path.clone(), vec![0]].concat()
    );
    assert_eq!(
        editor.path_of(b).unwrap(),
        [parent_path.clone(), vec![1]].concat()
    );
    assert_eq!(editor.children_of(parent), [a, b], "order is kept");
    assert_eq!(editor.parent_of(a), Some(parent));
    assert!(
        editor.index_of(a).is_none(),
        "children have no top-level index"
    );
    assert_eq!(editor.selected(), [a, b], "moved entities stay selected");
    assert!(
        close(
            editor.world_transform(a).unwrap().translation,
            Vec3::new(4.0, 1.0, 0.0)
        ),
        "reparenting keeps the world position"
    );
    let stored =
        ackee_editor_core::history::entity_at(editor.document(), &editor.path_of(a).unwrap())
            .unwrap();
    assert_eq!(stored.transform.translation, [1.0, 0.5, 0.0]);
    assert_eq!(stored.transform.scale, [0.5; 3]);
    let parent_row = row_of(&editor, parent);
    assert!(parent_row.has_children && parent_row.depth == 0);
    assert_eq!(row_of(&editor, b).depth, 1);

    // Moving the parent moves its children in the world.
    editor
        .set_transform(
            parent,
            ackee_engine::scene::Transform::from_xyz(2.0, 5.0, 0.0).with_scale(Vec3::splat(2.0)),
            None,
        )
        .unwrap();
    assert!(close(
        editor.world_transform(a).unwrap().translation,
        Vec3::new(4.0, 6.0, 0.0)
    ));
    editor.undo().unwrap();

    // The gizmo moves children in world space.
    let moved = ackee_engine::scene::Transform::from_xyz(0.0, 1.0, 0.0);
    editor
        .set_world_transform(a, moved, Some("gizmo".into()))
        .unwrap();
    editor.end_interaction();
    assert!(close(
        editor.world_transform(a).unwrap().translation,
        Vec3::new(0.0, 1.0, 0.0)
    ));
    assert!(close(
        editor.transform(a).unwrap().translation,
        Vec3::new(-1.0, 0.5, 0.0)
    ));
    editor.undo().unwrap();

    // Reorder among siblings: b before a.
    editor.reparent(&[b], DropTarget::Before(a)).unwrap();
    assert_eq!(editor.children_of(parent), [b, a]);
    assert!(
        editor
            .reparent(&[parent], DropTarget::Into(Some(a)))
            .is_err(),
        "no cycles"
    );
    editor.undo().unwrap();
    assert_eq!(editor.children_of(parent), [a, b]);

    // Duplicate and delete the selection, each as one step.
    let copies = editor.duplicate_selection().unwrap();
    assert_eq!(copies.len(), 2);
    assert_eq!(editor.children_of(parent).len(), 4);
    assert_eq!(
        editor.children_of(parent)[1],
        copies[0],
        "copies go right after"
    );
    assert_eq!(editor.selected(), copies);
    editor.delete_selection().unwrap();
    assert_eq!(editor.children_of(parent), [a, b]);
    assert!(editor.selected().is_empty());
    editor.undo().unwrap();
    editor.undo().unwrap();
    assert_eq!(editor.children_of(parent), [a, b]);

    // Deleting the parent takes its children along; undo brings the whole tree back.
    editor.delete(parent).unwrap();
    assert!(!editor.world().is_alive(a) && !editor.world().is_alive(b));
    editor.undo().unwrap();
    let parent = find(&editor, "Entity");
    assert_eq!(editor.children_of(parent).len(), 2);
    let restored_a = editor.children_of(parent)[0];
    assert!(close(
        editor.world_transform(restored_a).unwrap().translation,
        Vec3::new(4.0, 1.0, 0.0)
    ));

    // Shift+click style range selection over the hierarchy rows.
    let first = editor.children_of(parent)[0];
    editor.select(Some(parent));
    editor.select_range(editor.children_of(parent)[1]);
    assert_eq!(editor.selected().len(), 3);
    assert!(editor.is_selected(first));

    // Nested scenes save and load.
    let saved = editor.save().unwrap();
    let reloaded = SceneFile::load(&saved).unwrap();
    assert_eq!(&reloaded, editor.document());
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains("children"), "{text}");

    // Selection follows into play mode and back.
    editor.select(Some(first));
    editor.play();
    let live = editor.selection().expect("selected while playing");
    assert_eq!(
        editor
            .world()
            .get::<ackee_engine::scene::Name>(live)
            .unwrap()
            .0,
        "Cube"
    );
    assert_eq!(row_of(&editor, live).depth, 1);
    editor.stop();
    assert_eq!(
        editor.parent_of(editor.selection().unwrap()),
        Some(find(&editor, "Entity"))
    );

    // Unparent everything: back to the flat document we had before reparenting.
    let parent = find(&editor, "Entity");
    let children = editor.children_of(parent);
    editor
        .reparent(&children, DropTarget::After(parent))
        .unwrap();
    assert!(editor.children_of(parent).is_empty());
    assert_eq!(editor.document(), &before_reparent);

    while editor.history().undo_label().is_some() {
        editor.undo().unwrap();
    }
    assert_eq!(editor.document(), &original);
}

#[test]
fn prefab_children_are_shown_but_belong_to_the_instance() {
    use ackee_editor_core::DropTarget;
    use ackee_engine::scene::format::EntityDesc;

    let assets = demo_copy("prefab_children");
    std::fs::write(
        assets.join("prefabs/lamp.ron"),
        r#"(
            name: Some("Lamp"),
            mesh: Some(Cube),
            children: [
                (name: Some("Bulb"), transform: (translation: (0.0, 1.0, 0.0)), mesh: Some(Sphere)),
            ],
        )"#,
    )
    .unwrap();
    let mut editor = open(&assets, Vec::new());
    let lamp = editor
        .instantiate(&assets.join("prefabs/lamp.ron"), Vec3::new(3.0, 0.0, 0.0))
        .unwrap();
    let bulb = editor.children_of(lamp)[0];
    let bulb_row = row_of(&editor, bulb);
    assert_eq!(bulb_row.label, "Bulb");
    assert_eq!(bulb_row.path, None, "defined by the prefab");
    assert!(close(
        editor.world_transform(bulb).unwrap().translation,
        Vec3::new(3.0, 1.0, 0.0)
    ));
    assert!(editor.rename(bulb, "Nope").is_err());
    assert!(editor.delete(bulb).is_err());

    // Children added to the instance come after the prefab's and are saved on the instance.
    let switch = editor
        .create_in(Some(lamp), Preset::Empty.entity(), "Create child")
        .unwrap();
    assert_eq!(editor.children_of(lamp), [bulb, switch]);
    let lamp_path = editor.path_of(lamp).unwrap();
    assert_eq!(
        editor.path_of(switch).unwrap(),
        [lamp_path.clone(), vec![0]].concat()
    );
    let instance = ackee_editor_core::history::entity_at(editor.document(), &lamp_path).unwrap();
    assert_eq!(instance.children.len(), 1);
    assert_eq!(instance.prefab.as_deref(), Some("prefabs/lamp.ron"));

    // Editing the instance keeps both kinds of children.
    editor.rename(lamp, "Desk Lamp").unwrap();
    let lamp = find(&editor, "Desk Lamp");
    assert_eq!(editor.children_of(lamp).len(), 2);
    assert_eq!(
        editor
            .description(editor.children_of(lamp)[1])
            .unwrap()
            .name
            .as_deref(),
        Some("Entity")
    );
    assert!(
        editor
            .reparent(&[lamp], DropTarget::Into(Some(editor.children_of(lamp)[0])))
            .is_err()
    );
    let _: Option<EntityDesc> = editor.prefab_template(lamp);
}

/// "Make Prefab" on an entity that is already an instance: the new prefab names the one it
/// was an instance of, the entity resolves to what it was, and undo takes the file away.
#[test]
fn an_instance_is_made_into_a_prefab_of_its_own() {
    use ackee_engine::scene::format::EntityDesc;

    let assets = demo_copy("make_prefab");
    let mut editor = open(&assets, Vec::new());
    let platform = find(&editor, "Platform");
    let before = editor.description(platform).unwrap();
    let world_before = editor.world_transform(platform).unwrap();
    let path = editor.prefab_path_for(platform);
    assert!(path.ends_with("prefabs/platform.ron"), "{}", path.display());

    editor.make_prefab(platform, &path, true, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let prefab: EntityDesc = ron::from_str(&text).unwrap();
    assert_eq!(prefab.prefab.as_deref(), Some("prefabs/block.ron"));
    assert_eq!(prefab.id, None);

    let platform = find(&editor, "Platform");
    let instance = editor.instance(platform).unwrap();
    assert_eq!(instance.prefab.as_deref(), Some("prefabs/platform.ron"));
    assert!(
        instance.material.is_none(),
        "the material is the prefab's now"
    );
    let after = editor.description(platform).unwrap();
    assert_eq!(after.material, before.material);
    assert_eq!(after.collider, before.collider);
    assert_eq!(after.mesh, before.mesh);
    let world_after = editor.world_transform(platform).unwrap();
    assert!(close(world_after.translation, world_before.translation));
    assert!(close(world_after.scale, world_before.scale));
    // The next one is numbered.
    assert!(
        editor
            .prefab_path_for(platform)
            .ends_with("prefabs/platform_2.ron")
    );

    // Written over only on purpose.
    assert!(editor.make_prefab(platform, &path, false, false).is_err());

    editor.undo().unwrap();
    assert!(!path.exists());
    let platform = find(&editor, "Platform");
    assert_eq!(
        editor.instance(platform).unwrap().prefab.as_deref(),
        Some("prefabs/block.ron")
    );
    editor.redo().unwrap();
    assert!(path.is_file());
}

#[test]
fn replication_overrides_on_a_prefab_instance_survive_a_reload() {
    use ackee_engine::scene::format::{RelevancyDesc, ReplicatedDesc};

    let assets = demo_copy("prefab_replicated");
    let mut editor = open(&assets, Vec::new());
    let crate1 = find(&editor, "Crate1");
    assert_eq!(
        editor.description(crate1).unwrap().replicated,
        None,
        "prefabs/crate.ron replicates nothing"
    );

    let replicated = ReplicatedDesc {
        relevancy: RelevancyDesc::Distance,
        distance: 40.0,
        ..Default::default()
    };
    editor
        .modify(crate1, "Replication", None, |desc| {
            desc.replicated = Some(replicated.clone());
        })
        .unwrap();

    // The instance stores it as an override, and the resolved entity keeps it.
    let crate1 = find(&editor, "Crate1");
    let instance = &editor.document().entities[index(&editor, "Crate1")];
    assert_eq!(instance.prefab.as_deref(), Some("prefabs/crate.ron"));
    assert_eq!(instance.replicated.as_ref(), Some(&replicated));
    assert_eq!(
        editor.description(crate1).unwrap().replicated.as_ref(),
        Some(&replicated),
        "the override is not swallowed by the prefab merge"
    );

    editor.save().unwrap();
    let reopened = open(&assets, Vec::new());
    let crate1 = find(&reopened, "Crate1");
    assert_eq!(
        reopened.description(crate1).unwrap().replicated.as_ref(),
        Some(&replicated),
        "the override survives save and reload"
    );
}

#[test]
fn picking_selects_what_is_under_the_cursor() {
    let assets = demo_copy("pick");
    let mut editor = open(&assets, Vec::new());
    let crate3 = find(&editor, "Crate3");
    let position = editor.transform(crate3).unwrap().translation;
    let ray = Ray {
        origin: position + Vec3::new(0.0, 10.0, 0.0),
        direction: Vec3::NEG_Y,
    };
    assert_eq!(
        editor.pick(&ray),
        Some(crate3),
        "the top crate of the stack"
    );

    editor.select(Some(crate3));
    editor.frame_selection();
    assert!(editor.camera.focus.distance(position) < 0.01);

    // Moving the camera doesn't touch the document.
    editor
        .camera
        .orbit(ackee_engine::core::math::Vec2::new(50.0, 10.0));
    assert!(!editor.is_dirty());
}

#[test]
fn play_mode_runs_physics_and_stop_restores_the_scene() {
    let assets = demo_copy("play");
    let mut editor = open(&assets, Vec::new());
    let falling = editor
        .create(
            ackee_engine::scene::format::EntityDesc {
                transform: ackee_engine::scene::format::TransformDesc {
                    translation: [0.0, 8.0, 12.0],
                    ..Default::default()
                },
                ..Preset::PhysicsCube.entity()
            },
            "Create",
        )
        .unwrap();
    let document = editor.document().clone();
    editor.select(Some(falling));

    editor.play();
    assert_eq!(editor.state(), PlayState::Playing);
    let live: Vec<String> = editor.hierarchy().into_iter().map(|r| r.label).collect();
    let authored: Vec<String> = editor
        .document()
        .entities
        .iter()
        .map(|e| {
            e.name
                .clone()
                .unwrap_or_else(|| e.prefab.clone().unwrap_or_default())
        })
        .collect();
    assert_eq!(
        live[..3],
        authored[..3],
        "the live hierarchy keeps the scene order"
    );
    let playing = editor
        .selection()
        .expect("selection follows into play mode");
    assert_ne!(playing, falling, "play mode uses a fresh copy of the scene");
    assert!(
        editor.modify(playing, "x", None, |_| {}).is_err(),
        "no scene edits while playing"
    );

    for _ in 0..60 {
        editor.update(Duration::from_secs_f64(1.0 / 60.0));
        editor.end_frame();
    }
    let fallen = editor.transform(playing).unwrap().translation;
    assert!(fallen.y < 5.0, "gravity pulled the cube down: {fallen}");

    editor.pause();
    editor.update(Duration::from_secs(1));
    assert_eq!(
        editor.transform(playing).unwrap().translation,
        fallen,
        "paused"
    );
    editor.step();
    assert_ne!(
        editor.transform(playing).unwrap().translation,
        fallen,
        "stepped one frame"
    );

    // Changes made while playing are only live.
    let lifted = ackee_engine::scene::Transform::from_xyz(0.0, 30.0, 0.0);
    editor.set_transform(playing, lifted, None).unwrap();

    editor.stop();
    assert_eq!(editor.state(), PlayState::Editing);
    assert_eq!(editor.document(), &document);
    let restored = editor.selection().expect("selection follows back");
    assert_eq!(
        editor.transform(restored).unwrap().translation,
        Vec3::new(0.0, 8.0, 12.0)
    );
    assert_eq!(editor.hierarchy().len(), document.entities.len());
}

#[test]
fn environment_settings_are_undoable_scene_data() {
    let assets = demo_copy("environment");
    let mut editor = open(&assets, Vec::new());
    let mut environment = editor.environment();
    environment.exposure = 1.4;
    environment.gravity = [0.0, -3.0, 0.0];
    editor.set_environment(environment, None).unwrap();
    assert_eq!(editor.document().environment.exposure, 1.4);
    let physics = editor
        .world()
        .resource::<ackee_engine::physics::Physics>()
        .unwrap();
    assert_eq!(physics.gravity(), Vec3::new(0.0, -3.0, 0.0));
    let text = std::fs::read_to_string(editor.save().unwrap()).unwrap();
    assert!(text.contains("exposure: 1.4"), "{text}");
    editor.undo().unwrap();
    assert_eq!(editor.environment().exposure, 1.0);
}

/// Inspects and edits the Player's controller, in whichever language the module uses.
fn inspect_player(module: PathBuf, language_prefix: &str) -> Vec<(String, TypeDesc)> {
    let assets = demo_copy(&format!("inspect_{language_prefix}"));
    let mut editor = open(&assets, vec![module]);
    let player = find(&editor, "Player");

    let types: Vec<String> = editor
        .component_types()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    for expected in ["CameraFollow", "Pickup", "PlayerController", "ScoreManager"] {
        assert!(types.iter().any(|t| t == expected), "{types:?}");
    }

    let components = editor.components(player);
    let controller = components
        .iter()
        .find(|c| c.type_name == "PlayerController")
        .expect("the player has a controller");
    assert!(
        controller
            .language
            .as_deref()
            .is_some_and(|l| l.starts_with(language_prefix)),
        "{:?}",
        controller.language
    );
    let move_speed = controller
        .properties
        .iter()
        .find(|p| p.name == "move_speed")
        .unwrap();
    assert_eq!(move_speed.value, PropertyValue::F32(5.0));
    assert!(!move_speed.overridden);
    let signature: Vec<(String, TypeDesc)> = controller
        .properties
        .iter()
        .map(|p| (p.name.clone(), p.ty.clone()))
        .collect();

    // Edit a property: stored in the scene and written into the live object.
    editor
        .set_property(
            player,
            "PlayerController",
            "move_speed",
            PropertyValue::F32(9.5),
            None,
        )
        .unwrap();
    let row = |editor: &Editor| {
        editor.components(find(editor, "Player"))[0]
            .properties
            .iter()
            .find(|p| p.name == "move_speed")
            .unwrap()
            .clone()
    };
    assert_eq!(row(&editor).value, PropertyValue::F32(9.5));
    assert!(row(&editor).overridden);
    assert_eq!(
        find(&editor, "Player"),
        player,
        "properties change in place, no respawn"
    );
    let instance = &editor.document().entities[index(&editor, "Player")];
    assert_eq!(
        instance.components[0].properties["move_speed"],
        PropertyLiteral::Number(9.5)
    );

    // Prefab instances: a component property override on a pickup.
    let pickup = find(&editor, "PickupCorner");
    editor
        .set_property(pickup, "Pickup", "value", PropertyValue::F32(5.0), None)
        .unwrap();
    let pickup_instance = &editor.document().entities[index(&editor, "PickupCorner")];
    assert_eq!(pickup_instance.components.len(), 1);
    assert_eq!(pickup_instance.components[0].properties.len(), 1);
    assert!(editor.components(pickup)[0].inherited);
    assert!(
        editor.remove_component(pickup, "Pickup").is_err(),
        "inherited from the prefab"
    );

    // Reset goes back to the component's default (respawning the object).
    editor
        .reset_property(find(&editor, "Player"), "PlayerController", "move_speed")
        .unwrap();
    assert_eq!(row(&editor).value, PropertyValue::F32(5.0));
    assert!(!row(&editor).overridden);

    // Add and remove a component.
    let cube = editor.create(Preset::Cube.entity(), "Create").unwrap();
    editor.add_component(cube, "Pickup").unwrap();
    assert!(
        editor
            .add_component(find(&editor, "Cube"), "Pickup")
            .is_err()
    );
    let cube = find(&editor, "Cube");
    assert_eq!(
        editor.components(cube)[0].properties.len(),
        signature_len("Pickup", &editor, cube)
    );
    editor.remove_component(cube, "Pickup").unwrap();
    assert!(editor.components(find(&editor, "Cube")).is_empty());

    // Play: scripts run on the copy; edits made live don't survive stop.
    editor.play();
    let live_player = find(&editor, "Player");
    editor
        .set_property(
            live_player,
            "PlayerController",
            "jump_speed",
            PropertyValue::F32(1.0),
            None,
        )
        .unwrap();
    for _ in 0..30 {
        editor.update(Duration::from_secs_f64(1.0 / 60.0));
    }
    let components = editor.components(live_player);
    let controller = components
        .iter()
        .find(|c| c.type_name == "PlayerController")
        .unwrap();
    let initialized = controller
        .properties
        .iter()
        .find(|p| p.name == "initialized")
        .unwrap();
    assert_eq!(
        initialized.value,
        PropertyValue::Bool(true),
        "on_begin_play ran"
    );
    assert!(
        editor.globals().contains_key("camera_yaw"),
        "CameraFollow ticked"
    );
    editor.stop();
    let jump = editor.components(find(&editor, "Player"))[0]
        .properties
        .iter()
        .find(|p| p.name == "jump_speed")
        .unwrap()
        .value
        .clone();
    assert_eq!(jump, PropertyValue::F32(7.0));

    let camera = find(&editor, "Camera");
    let rotation = editor.transform(camera).unwrap().rotation;
    assert!(
        !rotation.abs_diff_eq(Quat::IDENTITY, 1e-3),
        "camera keeps its authored aim"
    );
    signature
}

fn signature_len(component: &str, editor: &Editor, entity: Entity) -> usize {
    editor
        .components(entity)
        .iter()
        .find(|c| c.type_name == component)
        .map_or(0, |c| c.properties.len())
}

#[test]
fn inspector_shows_the_same_properties_for_cpp_and_rust() {
    let rust = inspect_player(rust_module(), "Rust");
    assert_eq!(
        rust.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        [
            "move_speed",
            "jump_speed",
            "gravity",
            "vertical_velocity",
            "grounded",
            "spawn_point",
            "initialized",
            "player"
        ]
    );
    let Some(cpp) = cpp_module() else { return };
    let cpp = inspect_player(cpp, "C++");
    assert_eq!(cpp, rust, "both languages reflect identical properties");
}

fn probe_module() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target = root().join("target/ackee-test-modules/probe_rust");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_rust", "--target-dir"])
            .arg(&target)
            .current_dir(root())
            .status()
            .unwrap();
        assert!(status.success(), "building probe_rust failed");
        target.join("debug").join(format!(
            "{}probe_rust{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
    })
    .clone()
}

fn live_property(
    editor: &Editor,
    entity: Entity,
    component: &str,
    property: &str,
) -> PropertyValue {
    editor
        .components(entity)
        .into_iter()
        .find(|c| c.type_name == component)
        .and_then(|c| c.properties.into_iter().find(|p| p.name == property))
        .map(|p| p.value)
        .unwrap_or_else(|| panic!("no {component}.{property}"))
}

fn scene_property(
    editor: &Editor,
    entity: Entity,
    component: &str,
    property: &str,
) -> Option<PropertyLiteral> {
    editor
        .description(entity)?
        .components
        .into_iter()
        .find(|c| c.type_name == component)?
        .properties
        .get(property)
        .cloned()
}

#[test]
fn entity_references_follow_ids_through_duplicates_and_saves() {
    use ackee_editor_core::DropTarget;
    use ackee_engine::scene::format::EntityDesc;

    let assets = demo_copy("ids");
    std::fs::write(
        assets.join("prefabs/lamp.ron"),
        r#"(name: Some("Lamp"), children: [(name: Some("Bulb"))])"#,
    )
    .unwrap();
    let mut editor = open(&assets, vec![probe_module()]);
    let id = |editor: &Editor, entity: Entity| editor.description(entity).unwrap().id.unwrap();
    let with_id = |editor: &Editor, name: &str, wanted: u64| {
        editor
            .hierarchy()
            .into_iter()
            .filter(|row| row.label.starts_with(name))
            .map(|row| row.entity)
            .find(|&e| id(editor, e) == wanted)
            .unwrap_or_else(|| panic!("no {name} with id {wanted}"))
    };
    let mut ids: Vec<u64> = Vec::new();
    for entity in &editor.document().entities {
        entity.visit(&mut |e| ids.push(e.id.expect("opened scenes get ids")));
    }

    // New entities get fresh authored ids.
    let door = editor
        .create(
            EntityDesc {
                name: Some("Door".into()),
                ..Default::default()
            },
            "Create",
        )
        .unwrap();
    let switch = editor
        .create_in(
            Some(door),
            EntityDesc {
                name: Some("Switch".into()),
                ..Default::default()
            },
            "Create",
        )
        .unwrap();
    let (door_id, switch_id) = (id(&editor, door), id(&editor, switch));
    assert!(!ids.contains(&door_id) && !ids.contains(&switch_id) && door_id != switch_id);

    // An entity property is stored as the target's id and set on the live component.
    editor.add_component(door, "Inventory").unwrap();
    // Changing components respawns the entity (and its children).
    let (door, switch) = (
        with_id(&editor, "Door", door_id),
        with_id(&editor, "Switch", switch_id),
    );
    editor
        .set_property(
            door,
            "Inventory",
            "target",
            PropertyValue::Entity(switch.to_bits()),
            None,
        )
        .unwrap();
    assert_eq!(
        scene_property(&editor, door, "Inventory", "target"),
        Some(PropertyLiteral::Number(switch_id as f64))
    );
    assert_eq!(
        live_property(&editor, door, "Inventory", "target"),
        PropertyValue::Entity(switch.to_bits())
    );

    // Entities inherited from a prefab have no lasting id, so they can't be referenced.
    let lamp = editor
        .instantiate(&assets.join("prefabs/lamp.ron"), Vec3::ZERO)
        .unwrap();
    let bulb = editor.children_of(lamp)[0];
    let refused = editor.set_property(
        door,
        "Inventory",
        "target",
        PropertyValue::Entity(bulb.to_bits()),
        None,
    );
    assert!(refused.unwrap_err().contains("saved in this scene"));

    // A copy of the door points at the copy of its switch.
    let door_copy = editor.duplicate(door).unwrap();
    let switch_copy = editor.children_of(door_copy)[0];
    let copy_switch_id = id(&editor, switch_copy);
    assert_ne!(copy_switch_id, switch_id);
    assert_eq!(
        scene_property(&editor, door_copy, "Inventory", "target"),
        Some(PropertyLiteral::Number(copy_switch_id as f64))
    );
    assert_eq!(
        live_property(&editor, door_copy, "Inventory", "target"),
        PropertyValue::Entity(switch_copy.to_bits())
    );

    // Moving the switch out keeps the reference; so do saving and opening again.
    editor.reparent(&[switch], DropTarget::After(lamp)).unwrap();
    let (door, switch) = (
        with_id(&editor, "Door", door_id),
        with_id(&editor, "Switch", switch_id),
    );
    assert_eq!(
        live_property(&editor, door, "Inventory", "target"),
        PropertyValue::Entity(switch.to_bits())
    );
    editor.save().unwrap();
    let editor = open(&assets, vec![probe_module()]);
    let (door, switch) = (
        with_id(&editor, "Door", door_id),
        with_id(&editor, "Switch", switch_id),
    );
    assert_eq!(
        live_property(&editor, door, "Inventory", "target"),
        PropertyValue::Entity(switch.to_bits())
    );
}

#[test]
fn bakes_lighting_from_the_unsaved_document() {
    use ackee_engine::scene::format::{EntityDesc, LightProbesDesc};

    let dir = root().join("target/ackee-test-scratch/editor/bake");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Sun"), directional_light: Some(()), transform: (rotation: (-45.0, 0.0, 0.0))),
    (name: Some("Floor"), mesh: Some(Plane(uv_repeat: 1.0)), transform: (scale: (10.0, 1.0, 10.0))),
])"#,
    )
    .unwrap();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    let error = editor.bake_lighting().wait().unwrap_err();
    assert!(error.contains("no light probe volumes"), "{error}");

    editor
        .create(
            EntityDesc {
                name: Some("Probes".into()),
                light_probes: Some(LightProbesDesc {
                    size: [4.0, 2.0, 4.0],
                    spacing: 2.0,
                    samples: 32,
                    file: "lighting/level.probes".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            "Create probes",
        )
        .unwrap();
    assert!(editor.is_dirty(), "the volume isn't saved yet");
    let lines = editor.bake_lighting().wait().unwrap();
    assert_eq!(
        lines.len(),
        2,
        "the volume, and the time it took: {lines:?}"
    );
    assert!(
        lines[0].starts_with("baked Probes: 3x2x3 probes"),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with("baked 18 probes on the CPU in ")
            && lines[1].contains(" ms tracing ("),
        "{lines:?}"
    );
    let volume = ackee_engine::asset::load_light_probes(dir.join("lighting/level.probes")).unwrap();
    assert_eq!(volume.min, [-2.0, -1.0, -2.0]);
    editor.reload_light_probes();
}

#[test]
fn selected_lights_and_probe_volumes_have_gizmos() {
    use ackee_editor_core::gizmos::GizmoShape;

    let dir = root().join("target/ackee-test-scratch/editor/gizmos");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Lamp"), transform: (translation: (2.0, 3.0, 0.0)), point_light: Some((range: 5.0))),
    (name: Some("Spot"), spot_light: Some((range: 8.0, inner_degrees: 15.0, outer_degrees: 25.0))),
    (name: Some("Probes"), transform: (translation: (0.0, 1.5, 0.0)), light_probes: Some((size: (6.0, 3.0, 6.0), spacing: 3.0))),
    (name: Some("Crate"), mesh: Some(Cube)),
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

    let lamp = editor.gizmo_lines(find(&editor, "Lamp"));
    assert!(!lamp.is_empty() && lamp.iter().all(|l| l.shape == GizmoShape::LightRange));
    assert!(
        lamp.iter()
            .all(|l| (l.from.distance(Vec3::new(2.0, 3.0, 0.0)) - 5.0).abs() < 1e-3)
    );
    let spot = editor.gizmo_lines(find(&editor, "Spot"));
    assert!(spot.iter().any(|l| l.shape == GizmoShape::InnerCone));
    let probes = editor.gizmo_lines(find(&editor, "Probes"));
    assert_eq!(probes.len(), 12);
    assert_eq!(
        editor.probe_points(find(&editor, "Probes")).len(),
        3 * 2 * 3
    );
    assert!(editor.gizmo_lines(find(&editor, "Crate")).is_empty());
    assert!(editor.probe_points(find(&editor, "Crate")).is_empty());
}

#[test]
fn collision_layers_apply_live_and_save_to_the_project() {
    use ackee_engine::physics::CollisionLayers;

    let dir = root().join("target/ackee-test-scratch/editor/layers");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"layered\"\nlanguage = \"rust\"\n\n[game]\nscene = \"level.ron\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
    (name: Some("Ghost"), transform: (translation: (0.0, 2.0, 0.0)), rigid_body: Some(()), collider: Some((layer: "ghost"))),
])"#,
    )
    .unwrap();
    let open = || {
        Editor::new(
            World::new(),
            EditorOptions {
                project: Some(dir.clone()),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"))
    };
    let ghost_height_after_play = |editor: &mut Editor| {
        editor.play();
        for _ in 0..60 {
            editor.update(Duration::from_secs_f64(1.0 / 60.0));
            editor.end_frame();
        }
        let ghost = find(editor, "Ghost");
        let y = editor.transform(ghost).unwrap().translation.y;
        editor.stop();
        y
    };

    let mut editor = open();
    assert_eq!(
        editor.collision_layers().unwrap(),
        CollisionLayers::default()
    );
    let y = ghost_height_after_play(&mut editor);
    assert!(
        (y - 0.5).abs() < 0.05,
        "`ghost` is unknown, so default: {y}"
    );

    let ghost_layer = |ignore: bool| {
        let pairs = if ignore {
            vec![["ghost".to_owned(), "default".to_owned()]]
        } else {
            Vec::new()
        };
        CollisionLayers::new(&["ghost".to_owned()], &pairs).unwrap()
    };
    editor.set_collision_layers(&ghost_layer(true)).unwrap();
    let y = ghost_height_after_play(&mut editor);
    assert!(y < -2.0, "the ghost falls through the floor: {y}");
    editor.save_project_settings().unwrap();
    let saved = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    assert!(saved.contains("[physics.layers]"), "{saved}");
    assert!(saved.contains("name = \"layered\""), "{saved}");

    // A fresh editor reads them back.
    let mut reopened = open();
    assert_eq!(reopened.collision_layers().unwrap(), ghost_layer(true));
    reopened.set_collision_layers(&ghost_layer(false)).unwrap();
    let y = ghost_height_after_play(&mut reopened);
    assert!((y - 0.5).abs() < 0.05, "collides again: {y}");
}

/// A project's `[[graphs]]` load after its module: the graph interop sample's door graph is a
/// component type beside the Rust `Keypad`, and in play mode a code tried on the keypad opens
/// the door.
#[test]
fn projects_load_their_graph_modules() {
    use ackee_engine::ScriptHost;

    let target = root().join("target/ackee-test-modules/graph_interop_rust");
    let status = Command::new(env!("CARGO"))
        .args(["build", "-p", "graph_interop_rust", "--target-dir"])
        .arg(&target)
        .current_dir(root())
        .status()
        .unwrap();
    assert!(status.success(), "building graph_interop_rust failed");
    let module = target.join("debug").join(format!(
        "{}graph_interop_rust{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            project: Some(root().join("samples/graph_interop_rust")),
            modules: vec![module],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let types: Vec<(String, String)> = editor.component_types();
    for (name, qualified) in [
        ("Door", "vault.Door"),
        ("Keypad", "graph_interop_rust.Keypad"),
    ] {
        assert!(
            types.iter().any(|(n, q)| n == name && q == qualified),
            "{types:?}"
        );
    }

    editor.play();
    let keypad = find(&editor, "Keypad");
    editor.update(Duration::from_millis(16));
    let call = |editor: &mut Editor, component: &str, function: &str, args: &[PropertyValue]| {
        editor
            .world_mut()
            .resource_scope::<ScriptHost, _>(|world, host| {
                host.call_function(world, keypad, component, function, args)
            })
            .unwrap_or_else(|e| panic!("{e}"))
    };
    assert_eq!(
        call(
            &mut editor,
            "Keypad",
            "check_code",
            &[PropertyValue::I32(4213)]
        ),
        Some(PropertyValue::Bool(true))
    );
    for _ in 0..120 {
        editor.update(Duration::from_millis(16));
    }
    assert_eq!(
        call(&mut editor, "Door", "Progress", &[]),
        Some(PropertyValue::F32(1.0)),
        "the door graph handled code_accepted and opened"
    );
    editor.stop();
}

/// A graph project needs no module: the editor loads demo_graph's graphs as its components.
#[test]
fn graph_projects_open_without_a_module() {
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            project: Some(root().join("samples/demo_graph")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let types: Vec<String> = editor
        .component_types()
        .into_iter()
        .map(|(_, qualified)| qualified)
        .collect();
    assert_eq!(
        types,
        [
            "demo_graph.CameraFollow",
            "demo_graph.Pickup",
            "demo_graph.PlayerController",
            "demo_graph.ScoreManager"
        ]
    );
    assert!(editor.hierarchy().iter().any(|row| row.label == "Player"));
}

/// The graph debugger in play-in-editor: a breakpoint from the project's user file pauses
/// play inside a graph, a step moves to the next node, a pin's value reads back, and
/// continuing resumes play.
#[test]
fn graph_breakpoints_pause_play_step_and_resume() {
    use ackee_editor_core::graph_debug::{GraphBreakpoint, GraphSection, UserFile};
    use ackee_engine::graph::vm::StepMode;
    use ackee_engine::graph::{NodeId, Section};

    // A private copy of demo_graph and the demo assets: breakpoints are saved in the project.
    let dir = root().join("target/ackee-test-scratch/editor/graph_debug");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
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
    let set_score = GraphBreakpoint {
        graph: "demo_graph.ScoreManager".into(),
        section: GraphSection::EventGraph("EventGraph".into()),
        node: 6,
    };
    let mut editor = open();
    editor.set_graph_breakpoint(set_score.clone(), true);
    assert_eq!(
        UserFile::load(&project).graph_breakpoints,
        std::slice::from_ref(&set_score),
        "breakpoints live in the user file"
    );
    let mut editor = open();
    assert_eq!(editor.graph_breakpoints().collect::<Vec<_>>(), [&set_score]);

    let event = Section::EventGraph("EventGraph".into());
    let frame = Duration::from_millis(16);
    editor.play();
    editor.update(frame);
    assert_eq!(editor.state(), PlayState::Paused);
    let pause = editor.graph_pause().expect("paused in a graph").clone();
    assert_eq!(pause.type_name, "demo_graph.ScoreManager");
    assert_eq!(pause.stack.len(), 1);
    assert_eq!(
        (pause.stack[0].section.clone(), pause.stack[0].node),
        (event.clone(), NodeId(6))
    );
    // Paused play doesn't advance.
    editor.update(frame);
    assert_eq!(editor.graph_pause(), Some(&pause));

    // Step over `Set score` to the Branch after it; the score it read is on its pin.
    editor.graph_step(StepMode::Over);
    assert_eq!(editor.state(), PlayState::Paused);
    let stopped = editor.graph_pause().expect("still paused").stack[0].node;
    assert_eq!(stopped, NodeId(13));
    assert_eq!(
        editor.graph_pin_value(&event, NodeId(5), "Result"),
        Some(PropertyValue::F32(0.0))
    );

    // Continue: play resumes, and the breakpoint stops the next frame's Tick again.
    editor.graph_step(StepMode::Continue);
    assert_eq!(editor.state(), PlayState::Playing);
    editor.update(frame);
    assert_eq!(editor.state(), PlayState::Paused);
    let manager = editor.graph_pause().unwrap().entity;
    let trace = editor.graph_trace(manager, "demo_graph.ScoreManager");
    assert!(
        trace.iter().any(|t| t.node == NodeId(13)) && trace.iter().any(|t| t.node == NodeId(6)),
        "{trace:?}"
    );

    // Without the breakpoint, Play continues and keeps playing.
    editor.set_graph_breakpoint(set_score, false);
    editor.play();
    assert_eq!(editor.state(), PlayState::Playing);
    for _ in 0..3 {
        editor.update(frame);
    }
    assert_eq!(editor.state(), PlayState::Playing);
    assert!(editor.graph_pause().is_none());
    editor.stop();
    assert!(UserFile::load(&project).graph_breakpoints.is_empty());
}

#[test]
fn render_volumes_draw_their_shape_and_their_blend() {
    use ackee_editor_core::gizmos::GizmoShape;

    let dir = root().join("target/ackee-test-scratch/editor/render-volumes");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Interior"), transform: (translation: (0.0, 2.0, 0.0)), render_volume: Some((
        overrides: (exposure: Some(0.25)), shape: Box(size: (8.0, 4.0, 8.0)), blend: 1.0))),
    (name: Some("Bubble"), render_volume: Some((shape: Sphere(radius: 5.0), blend: 0.0))),
    (name: Some("Everywhere"), render_volume: Some((overrides: (exposure: Some(2.0))))),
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

    // A box, and the inner box its profile applies in full inside.
    let interior = editor.gizmo_lines(find(&editor, "Interior"));
    assert_eq!(interior.len(), 24, "two boxes of twelve edges");
    assert_eq!(
        interior
            .iter()
            .filter(|l| l.shape == GizmoShape::RenderVolumeInner)
            .count(),
        12
    );
    assert!(
        interior
            .iter()
            .all(|l| (l.from.y - 2.0).abs() <= 2.0 + 1e-3),
        "the box follows the entity"
    );

    // No blend distance, so there is nothing inside to draw.
    let bubble = editor.gizmo_lines(find(&editor, "Bubble"));
    assert!(!bubble.is_empty());
    assert!(
        bubble
            .iter()
            .all(|l| l.shape == GizmoShape::RenderVolume && (l.from.length() - 5.0).abs() < 1e-3)
    );

    // A global volume has no bounds to draw.
    assert!(editor.gizmo_lines(find(&editor, "Everywhere")).is_empty());
}

/// A reverb zone draws its box or sphere and, inside it, where it is heard at full strength;
/// the Reverb Zone preset places one.
#[test]
fn reverb_zones_draw_their_shape_and_their_blend() {
    use ackee_editor_core::Preset;
    use ackee_editor_core::gizmos::GizmoShape;

    let dir = root().join("target/ackee-test-scratch/editor/reverb-zones");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Station"), transform: (translation: (0.0, 2.0, 0.0)), reverb_zone: Some((
        half_extents: (4.0, 2.0, 4.0), preset: Station, blend: 1.0))),
    (name: Some("Cavern"), reverb_zone: Some((shape: Sphere, radius: 12.0, preset: Cavern,
        blend: 0.0))),
])"#,
    )
    .unwrap();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap();

    let station = editor.gizmo_lines(find(&editor, "Station"));
    assert_eq!(station.len(), 24, "two boxes of twelve edges");
    assert_eq!(
        station
            .iter()
            .filter(|l| l.shape == GizmoShape::ReverbZoneInner)
            .count(),
        12
    );
    assert!(station.iter().all(|l| (l.from.y - 2.0).abs() <= 2.0 + 1e-3));

    let cavern = editor.gizmo_lines(find(&editor, "Cavern"));
    assert!(!cavern.is_empty());
    assert!(
        cavern
            .iter()
            .all(|l| l.shape == GizmoShape::ReverbZone && (l.from.length() - 12.0).abs() < 1e-3)
    );

    let placed = editor
        .create(Preset::ReverbZone.entity(), "Create")
        .unwrap();
    assert!(
        editor
            .description(placed)
            .is_some_and(|desc| desc.reverb_zone.is_some())
    );
    assert!(!editor.gizmo_lines(placed).is_empty());
}

/// Rooms and portals (ADR 0064): the gizmos, the presets, how the scene's portals join its
/// rooms, what a view from a doorway reaches, and a group fitted with the room it holds.
#[test]
fn rooms_and_portals_are_drawn_joined_seen_and_fitted() {
    use ackee_editor_core::Preset;
    use ackee_editor_core::gizmos::GizmoShape;
    use ackee_engine::core::math::Vec3;

    let dir = root().join("target/ackee-test-scratch/editor/rooms");
    std::fs::create_dir_all(&dir).unwrap();
    // Two rooms along x with a wall between them at x = 3.1, a door in it, a window out of
    // the second, a stray portal in the middle of the first, and a group of crates.
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Hall"), transform: (translation: (0.0, 1.5, 0.0)),
     room: Some((half_extents: (3.0, 1.5, 3.0)))),
    (name: Some("Kitchen"), transform: (translation: (6.2, 1.5, 0.0)),
     room: Some((half_extents: (3.0, 1.5, 3.0)))),
    (name: Some("Door"), transform: (translation: (3.1, 1.05, 0.0),
     rotation: (0.0, 90.0, 0.0)), portal: Some((size: (1.0, 2.1), open: false))),
    (name: Some("Window"), transform: (translation: (9.3, 1.5, 0.0),
     rotation: (0.0, 90.0, 0.0)), portal: Some((size: (1.5, 1.2)))),
    (name: Some("Stray"), transform: (translation: (0.0, 1.0, 0.0)), portal: Some(())),
    (name: Some("Crates"), transform: (translation: (20.0, 0.0, 0.0)), children: [
        (name: Some("A"), mesh: Some(Cube), transform: (translation: (-1.0, 0.5, 0.0))),
        (name: Some("B"), mesh: Some(Cube), transform: (translation: (2.0, 1.5, 1.0))),
    ]),
])"#,
    )
    .unwrap();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    let (hall, kitchen, door, window, stray) = (
        find(&editor, "Hall"),
        find(&editor, "Kitchen"),
        find(&editor, "Door"),
        find(&editor, "Window"),
        find(&editor, "Stray"),
    );

    // The gizmos: a room's twelve edges; a shut door crossed out, an open window not.
    let room = editor.gizmo_lines(hall);
    assert_eq!(room.len(), 12);
    assert!(room.iter().all(|l| l.shape == GizmoShape::Room));
    let shut = editor.gizmo_lines(door);
    assert_eq!(shut.len(), 7, "four edges, a cross and the tick");
    assert!(shut.iter().all(|l| l.shape == GizmoShape::PortalShut));
    let open = editor.gizmo_lines(window);
    assert_eq!(open.len(), 5);
    assert!(open.iter().all(|l| l.shape == GizmoShape::Portal));

    // Joined as the renderer joins them: the door between the rooms (its +Z, turned to +x,
    // looks into the kitchen), the window from the kitchen to the outside, the stray nothing.
    let layout = editor.room_layout();
    assert_eq!(layout.rooms.len(), 2);
    let joined = |entity| layout.portals.iter().find(|p| p.entity == entity).unwrap();
    assert_eq!(
        (joined(door).back, joined(door).front),
        (Some(hall), Some(kitchen))
    );
    assert!(!joined(door).open);
    assert_eq!(
        (joined(window).back, joined(window).front),
        (Some(kitchen), None)
    );
    assert_eq!(layout.unjoined, vec![stray]);

    // In the hall looking at the shut door: the hall only. From outside, through the window:
    // the kitchen, and not the hall behind the shut door.
    let sight = editor.rooms_seen_from(
        Vec3::new(-2.0, 1.6, 0.0),
        Vec3::new(3.0, 1.2, 0.0),
        1.0,
        1.5,
    );
    assert_eq!(sight.camera_room, Some(hall));
    assert_eq!(sight.reached, vec![hall]);
    let sight = editor.rooms_seen_from(
        Vec3::new(14.0, 1.6, 0.0),
        Vec3::new(0.0, 1.5, 0.0),
        1.0,
        1.5,
    );
    assert_eq!(sight.camera_room, None);
    assert!(sight.outside);
    assert_eq!(sight.reached, vec![kitchen]);
    assert_eq!(sight.crossed, vec![window]);

    // A group fitted with the room it holds: the crates' bounds, in the group's frame.
    let crates = find(&editor, "Crates");
    let fitted = editor.fit_room_to_children(crates, 0.0).unwrap();
    assert_eq!(fitted.offset, [0.5, 1.0, 0.5]);
    assert_eq!(fitted.half_extents, [2.0, 1.0, 1.0]);
    assert!(
        editor
            .description(find(&editor, "Crates"))
            .is_some_and(|desc| desc.room == Some(fitted))
    );
    editor.undo().unwrap();
    assert!(
        editor
            .description(find(&editor, "Crates"))
            .is_some_and(|desc| desc.room.is_none())
    );
    assert!(
        editor
            .fit_room_to_children(find(&editor, "A"), 0.0)
            .is_err()
    );

    // The presets place a room and an open portal.
    for (preset, room) in [(Preset::Room, true), (Preset::Portal, false)] {
        let placed = editor.create(preset.entity(), "Create").unwrap();
        let desc = editor.description(placed).unwrap();
        assert_eq!((desc.room.is_some(), desc.portal.is_some()), (room, !room));
        assert!(!editor.gizmo_lines(placed).is_empty());
    }
}

/// The weather the editor's panel and the assistant's tools drive: the presets it can offer,
/// the scene's state, and the running state that play mode edits instead of the file.
#[test]
fn the_weather_is_edited_in_the_scene_and_in_the_running_game() {
    use ackee_engine::scene::format::WeatherDesc;
    use ackee_engine::weather::WeatherField;

    let assets = demo_copy("weather");
    let mut editor = open(&assets, Vec::new());

    // The engine's six are found from a project inside the repository, by their bare names.
    let presets = editor.weather_presets();
    for name in ["blizzard", "clear", "drizzle", "fog", "overcast", "storm"] {
        assert!(presets.iter().any(|p| p == name), "{presets:?}");
    }

    // A scene without the section has no weather at all, which is what every scene written
    // before Phase 21 is.
    assert!(editor.weather().is_none());
    assert!(editor.environment().weather.is_none());

    let mut environment = editor.environment();
    environment.weather = Some(WeatherDesc {
        time_of_day: 9.0,
        cloud_cover: 0.25,
        ..Default::default()
    });
    editor.set_environment(environment, None).unwrap();
    // Editing, the document owns it and the world is rebuilt from it, so the sun follows the
    // panel without anyone pressing Play.
    let weather = editor
        .weather()
        .expect("the scene's weather reaches the world");
    assert_eq!(weather.time_of_day, 9.0);
    assert_eq!(weather.cloud_cover(), 0.25);

    editor.play();
    assert_eq!(editor.state(), PlayState::Playing);
    let mut live = editor.live_weather().expect("the played copy has it too");
    live.cloud_cover = 1.0;
    live.time_of_day = 21.0;
    editor.set_live_weather(&live, 4.0).unwrap();

    let weather = editor.weather().expect("still playing");
    // The dial is a target walked to over the transition; the clock is a cut.
    assert_eq!(weather.time_of_day, 21.0);
    assert_eq!(weather.cloud_cover(), 0.25, "it has not arrived yet");
    assert_eq!(weather.target(WeatherField::CloudCover), 1.0);
    assert_eq!(
        weather.transition(WeatherField::CloudCover).remaining(),
        4.0
    );
    // And none of it reached the scene.
    assert_eq!(
        editor
            .document()
            .environment
            .weather
            .as_ref()
            .unwrap()
            .cloud_cover,
        0.25
    );

    // A preset applied live moves the targets and leaves the file alone.
    editor.apply_weather_preset("storm", 10.0).unwrap();
    let weather = editor.weather().expect("still playing");
    assert_eq!(weather.preset_name(), Some("storm"));
    assert!(weather.target(WeatherField::LightningRate) > 0.0);
    assert!(
        editor
            .document()
            .environment
            .weather
            .as_ref()
            .unwrap()
            .preset
            .is_none()
    );

    // Stopping puts the scene's own weather back.
    editor.stop();
    let weather = editor.weather().expect("the scene's weather is back");
    assert_eq!(weather.time_of_day, 9.0);
    assert_eq!(weather.preset_name(), None);
}

/// Play starts the scene as the game does: its rule switches and the project's (ADR 0156) are
/// on, and stopping puts them back.
#[test]
fn play_switches_the_rules_the_scene_and_the_project_name() {
    let assets = demo_copy("play_rules");
    let dir = assets.parent().unwrap().to_owned();
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"play_rules\"\nlanguage = \"rust\"\n\n[game]\nscene = \
         \"demo_assets/level.ron\"\n\n[rules]\ndisabled = [\"water\"]\n",
    )
    .unwrap();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir),
            ..Default::default()
        },
    )
    .unwrap();
    let on = |editor: &Editor, name: &str| {
        ackee_engine::ecs::rule(editor.world(), name).map(|rule| rule.enabled)
    };
    editor.set_rule("physics", Some(false)).unwrap();
    editor.play();
    editor.update(Duration::from_secs_f64(1.0 / 60.0));
    assert_eq!(on(&editor, "physics"), Some(false), "the scene's switch");
    assert_eq!(on(&editor, "water"), Some(false), "the project's switch");
    editor.stop();

    editor.set_rule("physics", None).unwrap();
    editor.play();
    editor.update(Duration::from_secs_f64(1.0 / 60.0));
    assert_eq!(on(&editor, "physics"), Some(true), "no longer the scene's");
    assert_eq!(on(&editor, "water"), Some(false));
    editor.stop();
}

/// ADR 0159: the first rule makes the scene's rules file, both in one undo step; Play loads it.
#[test]
fn data_rules_make_the_scenes_file_and_play_loads_them() {
    use ackee_engine::scene::rules_file::RuleDesc;
    let assets = demo_copy("data_rules");
    let mut editor = open(&assets, Vec::new());
    let rule = RuleDesc {
        name: "greet".into(),
        call: "game.greet".into(),
        ..Default::default()
    };
    let problem = editor.set_data_rule(None, rule.clone()).unwrap();
    assert!(problem.unwrap().contains("`game.greet`"));
    let path = assets.join(editor.rules_file().expect("the scene names it"));
    assert!(path.is_file());
    assert!(editor.set_data_rule(Some("nobody"), rule).is_err());

    editor.play();
    let rows = editor.data_rules().unwrap();
    assert_eq!(rows[0].desc.name, "greet");
    assert!(rows[0].problem.is_some());
    assert!(
        editor.remove_data_rule("greet").is_err(),
        "not while playing"
    );
    editor.stop();

    editor.undo().unwrap();
    assert_eq!(editor.rules_file(), None);
    assert!(!path.exists());
    assert!(editor.data_rules().unwrap().is_empty());
}
