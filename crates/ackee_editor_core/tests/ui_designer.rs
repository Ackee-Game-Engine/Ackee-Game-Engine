//! The UI designer (Phase 82b): previews at resolutions, UI scales and in the pseudo-locale,
//! anchors dragged without moving a node, gamepad navigation, editing with undo, and files
//! written and read back.

use std::path::PathBuf;

use ackee_editor_core::ui_designer::{ANCHOR_PRESETS, RESOLUTIONS, UiDesigner};
use ackee_scene::ui_layout::{Kind, Node, Slot, UiLayout};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/ui_designer")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    dir
}

/// Ackee Blaster's HUD, in a scratch asset directory.
fn blaster(name: &str) -> (PathBuf, UiDesigner) {
    let dir = scratch(name);
    let hud = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/blaster_assets/ui/hud.ui.ron");
    std::fs::copy(hud, dir.join("ui/hud.ui.ron")).unwrap();
    let designer = UiDesigner::open(&dir, "ui/hud.ui.ron").unwrap();
    (dir, designer)
}

fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.02)
}

#[test]
fn the_preview_follows_resolution_aspect_and_ui_scale() {
    let (_dir, mut designer) = blaster("resolutions");
    let lives = designer.layout.find("lives").unwrap();
    let icon = {
        let mut p = lives.clone();
        p.push(0);
        p
    };
    assert_eq!(
        designer.rect_of(&designer.layout.find("score").unwrap()),
        Some([28.0, 20.0, 0.0, 0.0])
    );
    // At 16:9 the first life sits 28 + 44 in from the right of 1280 units.
    assert_eq!(designer.rect_of(&icon), Some([1208.0, 22.0, 36.0, 36.0]));
    // 21:9 is wider in UI units: the lives follow the right edge.
    designer.preview.resolution = RESOLUTIONS.iter().position(|r| r.1 == 2560).unwrap();
    let wide = designer.frame().screen;
    assert_eq!(wide, [1706.6666, 720.0]);
    assert_eq!(designer.rect_of(&icon).unwrap()[0], wide[0] - 28.0 - 44.0);
    // A UI scale of 2 halves the screen in UI units; the score stays 28 in.
    designer.preview.resolution = 0;
    designer.preview.ui_scale = 2.0;
    assert_eq!(designer.frame().screen, [640.0, 360.0]);
    assert_eq!(designer.rect_of(&icon).unwrap()[0], 640.0 - 28.0 - 44.0);
}

#[test]
fn dragging_an_anchor_keeps_the_node_where_it_is() {
    let (_dir, mut designer) = blaster("anchors");
    let score = designer.layout.find("score").unwrap();
    let before = designer.rect_of(&score).unwrap();
    for (name, anchor, pivot) in ANCHOR_PRESETS {
        assert!(designer.set_anchors(&score, anchor, pivot), "{name}");
        let now = designer.rect_of(&score).unwrap();
        assert!(near(now, before), "{name}: {now:?} against {before:?}");
        assert_eq!(
            designer.layout.node(&score).unwrap().slot.anchor,
            anchor,
            "{name}"
        );
    }
    // Anchored to the right, the score now follows the right edge when the screen widens.
    assert!(designer.set_anchors(&score, [1.0, 0.0, 1.0, 0.0], [0.0, 0.0]));
    designer.preview.resolution = RESOLUTIONS.iter().position(|r| r.1 == 2560).unwrap();
    let moved = designer.rect_of(&score).unwrap();
    assert!(
        (moved[0] - (28.0 + 1706.6666 - 1280.0)).abs() < 0.02,
        "{moved:?}"
    );
}

#[test]
fn edits_undo_and_redo_and_the_file_reads_back() {
    let (dir, mut designer) = blaster("edits");
    let score = designer.layout.find("score").unwrap();
    designer.move_by(&score, [10.0, 5.0]);
    assert_eq!(designer.rect_of(&score).unwrap()[..2], [38.0, 25.0]);
    assert!(designer.dirty && designer.can_undo());
    assert!(designer.undo());
    assert_eq!(designer.rect_of(&score).unwrap()[..2], [28.0, 20.0]);
    assert!(designer.redo());
    designer.selected = Some(Vec::new());
    let added = designer.add("Button").unwrap();
    assert_eq!(designer.layout.node(&added).unwrap().id, "button");
    let again = designer.add("Button").unwrap();
    assert_eq!(
        designer.layout.node(&again).unwrap().id,
        "button2",
        "ids stay unique"
    );
    designer.save(&dir).unwrap();
    assert!(!designer.dirty);
    let reopened = UiDesigner::open(&dir, "ui/hud.ui.ron").unwrap();
    assert_eq!(reopened.layout, designer.layout);
    // A layout with a problem is not written.
    designer.edit(|layout| layout.root.children[0].id = "lives".into());
    let error = designer.save(&dir).unwrap_err();
    assert!(error.contains("`lives` is used twice"), "{error}");
    assert!(UiDesigner::open(&dir, "../outside.ui.ron").is_err());
    assert!(
        UiDesigner::create(&dir, "ui/hud.ui.ron", "menu").is_err(),
        "already there"
    );
    let mut menu = UiDesigner::create(&dir, "ui/menu.ui.ron", "menu").unwrap();
    menu.save(&dir).unwrap();
    assert_eq!(
        ackee_editor_core::ui_designer::layouts_in(&dir),
        ["ui/hud.ui.ron", "ui/menu.ui.ron"]
    );
}

#[test]
fn gamepad_navigation_steps_through_the_widgets_in_order() {
    let dir = scratch("focus");
    let mut designer = UiDesigner::create(&dir, "ui/menu.ui.ron", "menu").unwrap();
    let order: Vec<String> = designer
        .focus_order()
        .iter()
        .map(|p| designer.layout.node(p).unwrap().id.clone())
        .collect();
    assert_eq!(order, ["play", "options", "quit"]);
    designer.step_focus(true);
    assert_eq!(designer.focused(), designer.layout.find("play"));
    designer.step_focus(false);
    assert_eq!(designer.focused(), designer.layout.find("quit"), "wraps");
    // A widget added to the column joins the order at its end.
    designer.selected = designer.layout.find("buttons");
    designer.add("Toggle").unwrap();
    assert_eq!(designer.focus_order().len(), 4);
}

#[test]
fn the_pseudo_locale_shows_what_no_longer_fits() {
    let dir = scratch("pseudo");
    let mut designer = UiDesigner::create(&dir, "ui/tight.ui.ron", "empty").unwrap();
    designer.edit(|layout| {
        let mut label = Node::new(
            Kind::Text {
                text: "Settings".into(),
                key: String::new(),
            },
            Slot::at([0.0, 0.0], [10.0, 10.0], [100.0, 20.0]),
        );
        label.id = "label".into();
        layout.root.children.push(label);
    });
    assert!(
        designer.overflows().is_empty(),
        "{:?}",
        designer.overflows()
    );
    designer.preview.pseudo_locale = true;
    let over = designer.overflows();
    assert_eq!(over.len(), 1, "{over:?}");
    assert_eq!(over[0].path, designer.layout.find("label").unwrap());
    assert!(
        over[0].text.starts_with('[') && over[0].width > 100.0,
        "{over:?}"
    );
    // The file keeps the real text.
    assert!(
        UiLayout::parse(&designer.layout.to_ron())
            .unwrap()
            .root
            .children[0]
            .kind
            .text()
            == Some("Settings")
    );
}

#[test]
fn a_click_picks_the_node_drawn_on_top() {
    let dir = scratch("pick");
    let designer = UiDesigner::create(&dir, "ui/menu.ui.ron", "menu").unwrap();
    let play = designer.layout.find("play").unwrap();
    let rect = designer.rect_of(&play).unwrap();
    let inside = [rect[0] + 5.0, rect[1] + 5.0];
    assert_eq!(designer.pick(inside), Some(play));
    assert_eq!(designer.pick([1.0, 1.0]), None, "the root is not picked");
}
