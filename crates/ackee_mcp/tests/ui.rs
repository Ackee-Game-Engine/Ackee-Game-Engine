//! `ui.*` (Phase 82e): UI layouts created, read and edited through the MCP tools, each edit
//! checked by the layout's own schema and problems before it is written.

mod support;

use ackee_engine::scene::ui_layout::{Kind, UiLayout};
use serde_json::json;
use support::{failed, harness, ok};

#[test]
fn a_menu_is_made_edited_and_laid_out() {
    let (dir, _session, mut harness) = harness("ui_menu");
    let made = harness.call(
        "ui.create",
        json!({ "path": "ui/main.ui.ron", "template": "menu" }),
    );
    assert_eq!(ok(&made)["path"], "ui/main.ui.ron", "{made}");
    assert!(
        failed(&harness.call("ui.create", json!({ "path": "ui/main.ui.ron" })))
            .contains("already there")
    );
    // A fourth button, under the column, second from the top.
    let added = harness.call(
        "ui.add_node",
        json!({
            "path": "ui/main.ui.ron",
            "kind": "Button",
            "id": "continue",
            "parent": "buttons",
            "index": 1,
            "node": { "kind": { "Button": { "label": "Continue" } } },
        }),
    );
    assert_eq!(ok(&added)["id"], "continue", "{added}");
    // The same id again is made unique.
    let again = harness.call(
        "ui.add_node",
        json!({ "path": "ui/main.ui.ron", "kind": "Spacer", "id": "continue", "parent": "buttons" }),
    );
    assert_eq!(ok(&again)["id"], "continue2", "{again}");
    // The panel moves to the screen's top left, keeping its size.
    let set = harness.call(
        "ui.set_node",
        json!({
            "path": "ui/main.ui.ron",
            "id": "panel",
            "node": { "slot": { "anchor": [0, 0, 0, 0], "pivot": [0, 0], "pos": [40, 30] } },
        }),
    );
    assert_eq!(
        ok(&set)["node"]["slot"]["size"],
        json!([420.0, 360.0]),
        "{set}"
    );
    let read = harness.call("ui.layout", json!({ "path": "ui/main.ui.ron" }));
    let root = &ok(&read)["root"];
    let panel = &root["children"][0];
    assert_eq!(panel["id"], "panel");
    assert_eq!(panel["rect"], json!([40.0, 30.0, 420.0, 360.0]), "{read}");
    let column = &panel["children"][0];
    let ids: Vec<&str> = column["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["title", "continue", "play", "options", "quit", "continue2"]
    );
    // The continue button is where the column put it: under the title, inside the padding.
    assert_eq!(
        column["children"][1]["rect"],
        json!([64.0, 130.0, 372.0, 36.0])
    );
    assert_eq!(ok(&read)["problems"], json!([]));
    // At 21:9 and a UI scale of 2 the screen is smaller in UI units.
    let wide = harness.call(
        "ui.layout",
        json!({ "path": "ui/main.ui.ron", "width": 2560, "height": 1080, "ui_scale": 2.0 }),
    );
    assert_eq!(ok(&wide)["screen"], json!([853.33, 360.0]));
    // What is on disk is a layout the engine (and the SDKs) read.
    let on_disk = UiLayout::load(&dir.join("assets/ui/main.ui.ron")).unwrap();
    assert!(matches!(
        &on_disk.node(&on_disk.find("continue").unwrap()).unwrap().kind,
        Kind::Button { label } if label == "Continue"
    ));
}

#[test]
fn bad_edits_are_refused_and_leave_the_file_alone() {
    let (dir, _session, mut harness) = harness("ui_refused");
    ok(&harness.call(
        "ui.create",
        json!({ "path": "ui/hud.ui.ron", "template": "hud" }),
    ));
    let file = dir.join("assets/ui/hud.ui.ron");
    let before = std::fs::read_to_string(&file).unwrap();
    let refused = [
        (
            json!({ "path": "ui/hud.ui.ron", "kind": "Nope" }),
            "ui.add_node",
            "is not a kind of node",
        ),
        (
            json!({ "path": "ui/hud.ui.ron", "id": "score", "node": { "style": "missing" } }),
            "ui.set_node",
            "style `missing`",
        ),
        (
            json!({ "path": "ui/hud.ui.ron", "id": "score", "node": { "slot": { "anchor": [0, 1] } } }),
            "ui.set_node",
            "not a node",
        ),
        (
            json!({ "path": "ui/hud.ui.ron", "id": "safe", "parent": "score" }),
            "ui.move_node",
            "",
        ),
        (
            json!({ "path": "ui/hud.ui.ron", "id": "safe", "node": { "id": "score" } }),
            "ui.set_node",
            "used twice",
        ),
        (json!({ "path": "../outside.ui.ron" }), "ui.layout", ""),
        (
            json!({ "path": "ui/hud.ron" }),
            "ui.layout",
            "not a .ui.ron",
        ),
    ];
    for (args, tool, says) in refused {
        let message = failed(&harness.call(tool, args.clone()));
        assert!(message.contains(says), "{tool} {args}: {message}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            before,
            "{tool} {args}"
        );
    }
    // `safe` into its own child is refused by the move, not the schema.
    let message = failed(&harness.call(
        "ui.move_node",
        json!({ "path": "ui/hud.ui.ron", "id": "safe", "parent": "score" }),
    ));
    assert!(message.contains("inside itself"), "{message}");
}

#[test]
fn styles_themes_and_removal() {
    let (dir, _session, mut harness) = harness("ui_styles");
    ok(&harness.call(
        "ui.create",
        json!({ "path": "ui/hud.ui.ron", "template": "hud" }),
    ));
    let style = harness.call(
        "ui.set_style",
        json!({ "path": "ui/hud.ui.ron", "name": "big", "style": { "size": 48.0, "align": "Right" } }),
    );
    assert_eq!(ok(&style)["base"]["size"], 48.0, "{style}");
    let themed = harness.call(
        "ui.set_style",
        json!({
            "path": "ui/hud.ui.ron",
            "name": "big",
            "theme": "contrast",
            "style": { "color": [1, 1, 0, 1] },
        }),
    );
    assert_eq!(
        ok(&themed)["theme"]["color"],
        json!([1.0, 1.0, 0.0, 1.0]),
        "{themed}"
    );
    ok(&harness.call(
        "ui.set_node",
        json!({ "path": "ui/hud.ui.ron", "id": "score", "node": { "style": "big" } }),
    ));
    let layout = UiLayout::load(&dir.join("assets/ui/hud.ui.ron")).unwrap();
    assert_eq!(layout.style("big", "contrast").size, 48.0);
    assert_eq!(layout.style("big", "contrast").color, [1.0, 1.0, 0.0, 1.0]);
    // The theme's override can go; then the style a node still uses cannot.
    let unthemed = harness.call(
        "ui.set_style",
        json!({ "path": "ui/hud.ui.ron", "name": "big", "theme": "contrast", "style": null }),
    );
    assert_eq!(ok(&unthemed)["theme"], json!(null), "{unthemed}");
    let message = failed(&harness.call(
        "ui.set_style",
        json!({ "path": "ui/hud.ui.ron", "name": "big", "style": null }),
    ));
    assert!(message.contains("style `big`"), "{message}");
    let listed = harness.call("ui.layouts", json!({}));
    let layouts = ok(&listed)["layouts"].as_array().unwrap().clone();
    let hud = layouts
        .iter()
        .find(|l| l["path"] == "ui/hud.ui.ron")
        .expect("listed");
    assert_eq!(hud["nodes"], 3);
    let removed = harness.call(
        "ui.remove_node",
        json!({ "path": "ui/hud.ui.ron", "id": "safe" }),
    );
    assert_eq!(ok(&removed)["removed"], 2, "{removed}");
    assert_eq!(ok(&removed)["nodes"], 1);
}
