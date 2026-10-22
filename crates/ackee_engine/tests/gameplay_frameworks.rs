//! Gameplay frameworks in the cook (Phase 54): tags, effects and data tables are checked when a
//! game is packaged, and a table with a wrong cell fails with its line.

mod support;

use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};

const TAGS: &str = r#"(tags: ["Status.Burning", "Weapon.Rifle"])"#;
const BURN: &str = r#"(
    duration: Timed(3.0),
    period: Some(1.0),
    modifiers: [(attribute: "health", value: -5.0)],
    tags: ["Status.Burning"],
)"#;
const WEAPONS: &str = r#"(
    columns: [(name: "damage", type: Float), (name: "rounds", type: Int), (name: "model", type: Asset)],
    rows: [
        ("rifle", [Float(12.5), Int(30), Text("models/rifle.txt")]),
        ("pistol", [Float(6.0), Int(12), Text("models/rifle.txt")]),
    ],
)"#;

fn options(root: &std::path::Path) -> CookOptions {
    CookOptions {
        root: root.to_owned(),
        scene: None,
        input: None,
        compress_textures: false,
        cache: None,
        ..Default::default()
    }
}

#[test]
fn tags_effects_and_tables_are_cooked_and_a_wrong_cell_fails_with_its_line() {
    let scratch = support::scratch("gameplay_frameworks", "cook");
    let assets = scratch.join("assets");
    let _ = std::fs::remove_dir_all(&scratch);
    for (name, text) in [
        ("tags.ron", TAGS),
        ("effects/burn.effect.ron", BURN),
        ("tables/weapons.table.ron", WEAPONS),
        ("models/rifle.txt", "a rifle"),
    ] {
        let path = assets.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let report = cook_to_file(&options(&assets), &scratch.join("game.ackpak")).unwrap();
    assert_eq!(report.count(CookKind::Tags), 1);
    assert_eq!(report.count(CookKind::Effect), 1);
    assert_eq!(report.count(CookKind::DataTable), 1);

    // The pistol's rounds written as a float: the third line, counting a CSV's header.
    std::fs::write(
        assets.join("tables/weapons.table.ron"),
        WEAPONS.replace("Int(12)", "Float(12.0)"),
    )
    .unwrap();
    let error = cook_to_file(&options(&assets), &scratch.join("broken.ackpak")).unwrap_err();
    assert!(error.contains("weapons.table.ron"), "{error}");
    assert!(
        error.contains("line 3 (`pistol`), column `rounds`"),
        "{error}"
    );

    // An asset cell that names nothing fails too.
    std::fs::write(
        assets.join("tables/weapons.table.ron"),
        WEAPONS.replace(
            "Text(\"models/rifle.txt\")]),\n        (\"pistol\"",
            "Text(\"models/missing.glb\")]),\n        (\"pistol\"",
        ),
    )
    .unwrap();
    let error = cook_to_file(&options(&assets), &scratch.join("broken.ackpak")).unwrap_err();
    assert!(error.contains("models/missing.glb"), "{error}");
    let _ = std::fs::remove_dir_all(&scratch);
}
