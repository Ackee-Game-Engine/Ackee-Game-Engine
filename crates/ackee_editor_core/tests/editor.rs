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
use ackee_engine::reflect::{PropertyType, PropertyValue};
use ackee_engine::scene::format::{PropertyLiteral, SceneFile};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A private copy of the demo assets (and the shared sample assets they reference).
fn demo_copy(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    copy_dir(&root().join("samples/assets"), &dir.join("assets"));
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
    let original = SceneFile::load(&assets.join("level.ron")).unwrap();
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
fn inspect_player(module: PathBuf, language_prefix: &str) -> Vec<(String, PropertyType)> {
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
    let signature: Vec<(String, PropertyType)> = controller
        .properties
        .iter()
        .map(|p| (p.name.clone(), p.ty))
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
        .value;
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
            "initialized"
        ]
    );
    let Some(cpp) = cpp_module() else { return };
    let cpp = inspect_player(cpp, "C++");
    assert_eq!(cpp, rust, "both languages reflect identical properties");
}
