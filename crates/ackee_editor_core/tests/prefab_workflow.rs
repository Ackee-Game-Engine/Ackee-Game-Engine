//! Phase 47a: prefabs edited on their own, an instance's overrides applied to its prefab or
//! reverted one section at a time (each one undo step), and variants of variants. That every
//! sample scene still resolves to the entities it always did is `ackee_scene`'s
//! `sample_scenes` test.

use std::path::{Path, PathBuf};

use ackee_editor_core::prefab_edit::PrefabOverride;
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::scene::format::{EntityDesc, MeshDesc};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

const CRATE: &str = r#"(
    name: Some("Crate"),
    mesh: Some(Cube),
    material: Some((base_color: (0.6, 0.4, 0.2, 1.0))),
)"#;

fn project(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("prefabs/crate.ron"), CRATE).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("Camera"), camera: Some(())),
            (id: Some(2), name: Some("Red crate"), prefab: Some("prefabs/crate.ron"),
             transform: (translation: (2.0, 0.0, 0.0)),
             material: Some((base_color: (0.9, 0.1, 0.1, 1.0))),
             collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5))))),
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

fn prefab_file(dir: &Path) -> EntityDesc {
    ron::from_str(&std::fs::read_to_string(dir.join("prefabs/crate.ron")).unwrap()).unwrap()
}

#[test]
fn an_instances_overrides_apply_and_revert_one_at_a_time_with_undo() {
    let dir = project("prefab_overrides");
    let mut editor = open(&dir);
    // An edit respawns the instance, so it is found by name after each.
    let red = |editor: &Editor| find(editor, "Red crate");
    let section = |name: &str| PrefabOverride::Section(name.into());
    assert_eq!(
        editor.prefab_overrides(red(&editor)).unwrap(),
        vec![section("collider"), section("material")]
    );

    // Revert the colour: the prefab's shows through; undo brings the red back.
    editor
        .revert_override(red(&editor), &section("material"))
        .unwrap();
    assert_eq!(
        editor.prefab_overrides(red(&editor)).unwrap(),
        vec![section("collider")]
    );
    let shown = editor.description(red(&editor)).unwrap();
    assert_eq!(shown.material.unwrap().base_color, [0.6, 0.4, 0.2, 1.0]);
    editor.undo().unwrap();
    assert_eq!(
        editor
            .description(red(&editor))
            .unwrap()
            .material
            .unwrap()
            .base_color,
        [0.9, 0.1, 0.1, 1.0]
    );

    // Apply the collider: the prefab file gets it, the instance stops overriding it, and it
    // still has it, now inherited. Undo takes the file and the instance back together.
    let before = std::fs::read_to_string(dir.join("prefabs/crate.ron")).unwrap();
    editor
        .apply_override(red(&editor), &section("collider"))
        .unwrap();
    assert!(
        prefab_file(&dir).collider.is_some(),
        "written to the prefab"
    );
    assert_eq!(
        prefab_file(&dir).mesh,
        Some(MeshDesc::Cube),
        "the rest kept"
    );
    assert_eq!(
        editor.prefab_overrides(red(&editor)).unwrap(),
        vec![section("material")]
    );
    assert!(
        editor.description(red(&editor)).unwrap().collider.is_some(),
        "inherited now"
    );
    editor.undo().unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("prefabs/crate.ron")).unwrap(),
        before
    );
    assert_eq!(
        editor.prefab_overrides(red(&editor)).unwrap(),
        vec![section("collider"), section("material")]
    );
    assert!(
        editor
            .revert_override(red(&editor), &PrefabOverride::Component("x.Y".into()))
            .is_err()
    );
}

#[test]
fn a_prefab_is_edited_on_its_own_and_the_scene_comes_back() {
    let dir = project("prefab_mode");
    let mut editor = open(&dir);
    editor.open_prefab(&dir.join("prefabs/crate.ron")).unwrap();
    assert!(editor.editing_prefab().is_some());
    let root_entity = find(&editor, "Crate");
    editor.rename(root_entity, "Box").unwrap();
    editor.save().unwrap();
    let saved = prefab_file(&dir);
    assert_eq!(saved.name.as_deref(), Some("Box"));
    assert_eq!(saved.mesh, Some(MeshDesc::Cube));
    assert!(saved.id.is_none(), "a template keeps no ids");
    editor.close_prefab().unwrap();
    assert!(editor.editing_prefab().is_none());
    assert_eq!(editor.scene_path(), Some(dir.join("level.ron").as_path()));
    // The instance names itself, so it keeps its name; it shows the prefab's mesh.
    let red = find(&editor, "Red crate");
    assert_eq!(editor.description(red).unwrap().mesh, Some(MeshDesc::Cube));
}

#[test]
fn a_variant_of_a_variant_resolves_its_components_in_order() {
    let dir = project("prefab_variants");
    std::fs::write(
        dir.join("prefabs/base.ron"),
        r#"(
            name: Some("Base"),
            mesh: Some(Cube),
            material: Some((base_color: (1.0, 0.0, 0.0, 1.0))),
            components: [(type: "game.Stats", properties: {"speed": 1.0, "armour": 1.0})],
        )"#,
    )
    .unwrap();
    let mut editor = open(&dir);
    editor
        .make_variant(&dir.join("prefabs/base.ron"), &dir.join("prefabs/fast.ron"))
        .unwrap();
    assert!(
        editor
            .make_variant(&dir.join("prefabs/fast.ron"), &dir.join("prefabs/fast.ron"))
            .is_err(),
        "not of itself"
    );
    // The variant overrides the colour and the speed; a variant of it, the armour and a light.
    std::fs::write(
        dir.join("prefabs/fast.ron"),
        r#"(
            prefab: Some("prefabs/base.ron"),
            material: Some((base_color: (0.0, 0.0, 1.0, 1.0))),
            components: [(type: "game.Stats", properties: {"speed": 3.0})],
        )"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("prefabs/armoured.ron"),
        r#"(
            prefab: Some("prefabs/fast.ron"),
            components: [(type: "game.Stats", properties: {"armour": 5.0}), (type: "game.Glow", properties: {})],
            point_light: Some(()),
        )"#,
    )
    .unwrap();
    let instance = EntityDesc {
        prefab: Some("prefabs/armoured.ron".into()),
        ..Default::default()
    };
    let resolved = ackee_editor_core::prefab::resolve(&instance, &dir).unwrap();
    assert_eq!(resolved.name.as_deref(), Some("Base"));
    assert_eq!(resolved.mesh, Some(MeshDesc::Cube));
    assert_eq!(resolved.material.unwrap().base_color, [0.0, 0.0, 1.0, 1.0]);
    assert!(resolved.point_light.is_some());
    let types: Vec<&str> = resolved
        .components
        .iter()
        .map(|c| c.type_name.as_str())
        .collect();
    assert_eq!(
        types,
        ["game.Stats", "game.Glow"],
        "the base's components first"
    );
    let stats = &resolved.components[0].properties;
    let number = |key: &str| match stats[key] {
        ackee_engine::scene::format::PropertyLiteral::Number(n) => n,
        ref other => panic!("{other:?}"),
    };
    assert_eq!((number("speed"), number("armour")), (3.0, 5.0));
}

/// Phase 47a: a gameplay component's overrides apply and revert as a section's do. Applying
/// merges the instance's properties over the prefab's (adding the component to the prefab if
/// it hasn't got it); reverting takes the instance's properties off. Each is one undo step,
/// the file and the instance together.
#[test]
fn a_components_overrides_apply_and_revert_with_undo() {
    let dir = project("prefab_component_overrides");
    std::fs::write(
        dir.join("prefabs/crate.ron"),
        r#"(
    name: Some("Crate"),
    mesh: Some(Cube),
    components: [(type: "game.Stats", properties: {"speed": 1.0, "armour": 1.0})],
)"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(2), name: Some("Fast crate"), prefab: Some("prefabs/crate.ron"),
             components: [
                (type: "game.Stats", properties: {"speed": 3.0}),
                (type: "game.Glow", properties: {"strength": 2.0}),
             ]),
        ])"#,
    )
    .unwrap();
    let mut editor = open(&dir);
    let fast = |editor: &Editor| find(editor, "Fast crate");
    let component = |name: &str| PrefabOverride::Component(name.into());
    assert_eq!(
        editor.prefab_overrides(fast(&editor)).unwrap(),
        vec![component("game.Stats"), component("game.Glow")]
    );
    let number = |entity: &EntityDesc, ty: &str, key: &str| {
        let found = entity
            .components
            .iter()
            .find(|c| c.type_name == ty)
            .unwrap_or_else(|| panic!("no {ty}"));
        match found.properties.get(key) {
            Some(ackee_engine::scene::format::PropertyLiteral::Number(n)) => Some(*n),
            _ => None,
        }
    };

    // Revert the speed: the prefab's 1.0 shows through, and its armour all along.
    editor
        .revert_override(fast(&editor), &component("game.Stats"))
        .unwrap();
    assert_eq!(
        editor.prefab_overrides(fast(&editor)).unwrap(),
        vec![component("game.Glow")]
    );
    let shown = editor.description(fast(&editor)).unwrap();
    assert_eq!(number(&shown, "game.Stats", "speed"), Some(1.0));
    assert_eq!(number(&shown, "game.Stats", "armour"), Some(1.0));
    editor.undo().unwrap();
    let shown = editor.description(fast(&editor)).unwrap();
    assert_eq!(number(&shown, "game.Stats", "speed"), Some(3.0));
    assert_eq!(
        number(&shown, "game.Stats", "armour"),
        Some(1.0),
        "merged, not replaced"
    );

    // Apply the speed: merged over the prefab's properties, which keep the armour.
    let before = std::fs::read_to_string(dir.join("prefabs/crate.ron")).unwrap();
    editor
        .apply_override(fast(&editor), &component("game.Stats"))
        .unwrap();
    let file = prefab_file(&dir);
    assert_eq!(number(&file, "game.Stats", "speed"), Some(3.0));
    assert_eq!(number(&file, "game.Stats", "armour"), Some(1.0));
    assert_eq!(
        editor.prefab_overrides(fast(&editor)).unwrap(),
        vec![component("game.Glow")]
    );
    // Apply a component the prefab lacks: it is added to the prefab.
    editor
        .apply_override(fast(&editor), &component("game.Glow"))
        .unwrap();
    let file = prefab_file(&dir);
    assert_eq!(number(&file, "game.Glow", "strength"), Some(2.0));
    assert!(editor.prefab_overrides(fast(&editor)).unwrap().is_empty());
    let shown = editor.description(fast(&editor)).unwrap();
    assert_eq!(
        number(&shown, "game.Stats", "speed"),
        Some(3.0),
        "inherited now"
    );
    assert_eq!(number(&shown, "game.Glow", "strength"), Some(2.0));

    // Undo, twice: the file and the instance come back together each time.
    editor.undo().unwrap();
    assert!(
        prefab_file(&dir)
            .components
            .iter()
            .all(|c| c.type_name != "game.Glow")
    );
    editor.undo().unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("prefabs/crate.ron")).unwrap(),
        before
    );
    assert_eq!(
        editor.prefab_overrides(fast(&editor)).unwrap(),
        vec![component("game.Stats"), component("game.Glow")]
    );
    editor.redo().unwrap();
    assert_eq!(number(&prefab_file(&dir), "game.Stats", "speed"), Some(3.0));
}
