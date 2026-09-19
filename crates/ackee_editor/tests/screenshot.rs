//! Renders the whole editor UI offscreen on the demo level.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set, as it is in CI.

use std::path::PathBuf;

use ackee_editor::{EditorApp, ViewCamera};
use ackee_editor_core::EditorOptions;
use ackee_engine::asset::ImageData;
use ackee_engine::core::log::LogBuffer;

fn demo_scene() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/demo_assets/level.ron")
}

fn render(setup: impl FnOnce(&mut EditorApp), frames: u32) -> Option<ImageData> {
    let options = EditorOptions {
        scene: Some(demo_scene()),
        ..Default::default()
    };
    match ackee_editor::screenshot(options, [1280, 720], frames, LogBuffer::new(100), setup) {
        Ok(image) => Some(image),
        Err(error)
            if error.contains("no suitable GPU adapter")
                && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU test: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

fn distinct_colors(image: &ImageData, x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> usize {
    let mut colors = std::collections::HashSet::new();
    for y in y.step_by(7) {
        for x in x.clone().step_by(7) {
            colors.insert(image.pixel(x, y));
        }
    }
    colors.len()
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

#[test]
fn editor_renders_panels_and_the_scene() {
    let Some(image) = render(
        |app| {
            let find = |app: &EditorApp, name: &str| {
                app.editor
                    .hierarchy()
                    .into_iter()
                    .find(|row| row.label == name)
                    .map(|row| row.entity)
                    .unwrap()
            };
            // Show a small tree in the hierarchy.
            let (crate2, crate3) = (find(app, "Crate2"), find(app, "Crate3"));
            app.editor
                .reparent(&[crate3], ackee_editor_core::DropTarget::Into(Some(crate2)))
                .unwrap();
            app.editor.select(Some(crate3));
        },
        4,
    ) else {
        return;
    };
    assert_eq!((image.width, image.height), (1280, 720));
    save(&image, "editor.png");

    // The viewport (center) shows the lit, textured level; the side panels show text on a
    // flat background.
    let viewport = distinct_colors(&image, 360..920, 120..420);
    assert!(
        viewport > 60,
        "viewport shows the scene ({viewport} colors)"
    );
    let hierarchy = distinct_colors(&image, 10..200, 100..600);
    assert!(
        hierarchy > 4,
        "hierarchy lists entities ({hierarchy} colors)"
    );
    let menu = image.pixel(640, 8);
    assert!(
        menu[..3].iter().all(|&c| c < 80),
        "dark theme menu bar, got {menu:?}"
    );
}

/// Every panel the Window menu opens draws, in front of the others, without a panic: the
/// panels that sit behind another tab by default are otherwise never drawn by a test.
#[test]
fn every_panel_draws() {
    use ackee_editor::Tab;

    for tab in [
        Tab::Scene,
        Tab::Terrain,
        Tab::Console,
        Tab::Profiler,
        Tab::Network,
        Tab::History,
    ] {
        let Some(image) = render(
            |app| {
                if app.dock.find_tab(&tab).is_none() {
                    app.dock.push_to_focused_leaf(tab);
                }
                let found = app.dock.find_tab(&tab).unwrap();
                let _ = app.dock.set_active_tab(found);
                // Something in the history, and something for the console to say.
                let first = app.editor.hierarchy().first().map(|row| row.entity);
                app.editor.select(first);
                app.editor.duplicate_selection().unwrap();
                app.ui.log.push("WARN the same line".to_owned());
                app.ui.log.push("WARN the same line".to_owned());
            },
            3,
        ) else {
            return;
        };
        save(
            &image,
            &format!(
                "editor_{}.png",
                tab.title().to_lowercase().replace(' ', "_")
            ),
        );
    }
}

#[test]
fn play_mode_shows_the_game_camera() {
    let Some(editing) = render(|_| {}, 3) else {
        return;
    };
    let Some(playing) = render(
        |app| {
            app.toggle_play();
            assert_eq!(app.ui.view, ViewCamera::Game);
        },
        30,
    ) else {
        return;
    };
    save(&playing, "editor_playing.png");
    let differing = (120..420)
        .step_by(10)
        .flat_map(|y| (360..920).step_by(10).map(move |x| (x, y)))
        .filter(|&(x, y)| editing.pixel(x, y) != playing.pixel(x, y))
        .count();
    assert!(
        differing > 500,
        "the game camera sees a different view ({differing} pixels differ)"
    );
}

#[test]
fn networked_play_shows_a_view_per_client() {
    use ackee_editor::Tab;
    use ackee_editor_core::{NetPlayMode, NetPlaySettings};

    let Some(image) = render(
        |app| {
            app.editor.net_play = NetPlaySettings {
                mode: NetPlayMode::ListenServer,
                clients: 2,
                conditions: ackee_engine::net::NetworkConditions::PERFECT,
            };
            app.toggle_play();
            assert_eq!(app.editor.play_clients(), 2);
            for index in 0..2 {
                assert!(
                    app.dock.find_tab(&Tab::Client(index)).is_some(),
                    "client {index} has a view"
                );
            }
            // Bring the first client's view to the front and give it the keyboard.
            let client = app.dock.find_tab(&Tab::Client(0)).unwrap();
            let _ = app.dock.set_active_tab(client);
            app.editor.focus_play_client(Some(0));
        },
        30,
    ) else {
        return;
    };
    save(&image, "editor_net_play.png");
    // The client renders its own copy of the level where the viewport was.
    let view = distinct_colors(&image, 360..920, 160..420);
    assert!(
        view > 60,
        "the client's view shows the level ({view} colors)"
    );
}
