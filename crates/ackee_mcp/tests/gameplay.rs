//! The `gameplay.table` and `gameplay.table_import` tools (Phase 54c): a data table read as rows
//! and as CSV, and written back from CSV, checked cell by cell.

mod support;

use serde_json::json;
use support::{failed, harness, ok};

const WEAPONS: &str = r#"(
    row_type: Some("game.Weapon"),
    columns: [(name: "damage", type: Float), (name: "rounds", type: Int), (name: "name", type: Text)],
    rows: [
        ("rifle", [Float(30.5), Int(30), Text("Rifle")]),
        ("pistol", [Float(12.0), Int(12), Text("Side arm, \"old\"")]),
    ],
)"#;

fn with_table(name: &str) -> (std::path::PathBuf, ackee_mcp::testing::Harness) {
    let (dir, _session, harness) = harness(name);
    std::fs::create_dir_all(dir.join("assets/tables")).unwrap();
    std::fs::write(dir.join("assets/tables/weapons.table.ron"), WEAPONS).unwrap();
    (dir, harness)
}

#[test]
fn a_table_is_read_as_rows_and_as_csv() {
    let (_dir, mut harness) = with_table("gameplay_table");
    let result = harness.call(
        "gameplay.table",
        json!({ "path": "tables/weapons.table.ron" }),
    );
    let table = ok(&result);
    assert_eq!(
        table["columns"],
        json!([
            { "name": "damage", "type": "Float" },
            { "name": "rounds", "type": "Int" },
            { "name": "name", "type": "Text" },
        ])
    );
    assert_eq!(table["rows"][0]["key"], "rifle");
    assert_eq!(
        table["rows"][0]["cells"],
        json!([{ "Float": 30.5 }, { "Int": 30 }, { "Text": "Rifle" }])
    );
    assert_eq!(table["rows"][1]["key"], "pistol");
    // No module here reflects `game.Weapon`: the row type is named, not checked.
    assert_eq!(table["row_type"]["name"], "game.Weapon");
    assert_eq!(table["row_type"]["known"], false);

    let result = harness.call(
        "gameplay.table",
        json!({ "path": "tables/weapons.table.ron", "csv": true }),
    );
    let csv = ok(&result)["csv"].as_str().unwrap().to_owned();
    assert_eq!(
        csv,
        "key,damage,rounds,name\nrifle,30.5,30,Rifle\npistol,12.0,12,\"Side arm, \"\"old\"\"\"\n"
    );

    // Only tables, and only under the asset directory.
    for path in [
        "level.ron",
        "../outside.table.ron",
        "C:/elsewhere.table.ron",
    ] {
        let message = failed(&harness.call("gameplay.table", json!({ "path": path })));
        assert!(
            message.contains("is not a *.table.ron"),
            "{path}: {message}"
        );
    }
}

#[test]
fn csv_written_back_replaces_the_rows_and_a_wrong_cell_names_its_line() {
    let (dir, mut harness) = with_table("gameplay_table_import");
    let csv = "key,damage,rounds,name\nrifle,31.0,30,Rifle\nshotgun,8.25,6,Pump\n";
    let result = harness.call(
        "gameplay.table_import",
        json!({ "path": "tables/weapons.table.ron", "csv": csv }),
    );
    assert_eq!(ok(&result)["rows"], 2);
    // Read back: the same CSV (floats are written with their point), and the row type kept.
    let result = harness.call(
        "gameplay.table",
        json!({ "path": "tables/weapons.table.ron", "csv": true }),
    );
    assert_eq!(ok(&result)["csv"], csv);
    let text = std::fs::read_to_string(dir.join("assets/tables/weapons.table.ron")).unwrap();
    assert!(text.contains("game.Weapon"), "{text}");

    // A cell of the wrong type is refused with its line, and the file is left as it was.
    let message = failed(&harness.call(
        "gameplay.table_import",
        json!({
            "path": "tables/weapons.table.ron",
            "csv": "key,damage,rounds,name\nrifle,31.0,30,Rifle\nshotgun,8.25,six,Pump\n",
        }),
    ));
    assert!(message.contains("line 3"), "{message}");
    assert!(message.contains("rounds"), "{message}");
    let after = std::fs::read_to_string(dir.join("assets/tables/weapons.table.ron")).unwrap();
    assert_eq!(after, text);
}
