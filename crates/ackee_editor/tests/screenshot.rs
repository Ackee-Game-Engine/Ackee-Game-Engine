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
    render_sized([1280, 720], setup, frames)
}

/// The same at another window size, for a panel too long to fit in 720 pixels.
fn render_sized(
    size: [u32; 2],
    setup: impl FnOnce(&mut EditorApp),
    frames: u32,
) -> Option<ImageData> {
    let options = EditorOptions {
        scene: Some(demo_scene()),
        ..Default::default()
    };
    match ackee_editor::screenshot(options, size, frames, LogBuffer::new(100), setup) {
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
        Tab::Debugger,
        Tab::Problems,
        Tab::Pipeline,
        Tab::SourceControl,
        Tab::World,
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
                app.ui
                    .log
                    .push("ERROR something the problems panel should keep".to_owned());
                app.ui.notify("Saved level.ron");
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

/// The Graphics menu's switches reach the renderer: with the project's switches at Balanced
/// (TAA, ambient occlusion, bloom, screen-space reflections) the scene view is not the frame
/// the demo level draws by itself, which asks for none of them. And the menu, opened, draws.
#[test]
fn the_graphics_menu_switches_what_every_scene_draws() {
    use ackee_project::graphics::GraphicsSection;

    let Some(plain) = render(|_| {}, 6) else {
        return;
    };
    let Some(switched) = render(
        |app| {
            let balanced = GraphicsSection::parse_arg("balanced").unwrap();
            app.editor.set_graphics(balanced.clone()).unwrap();
            assert_eq!(app.editor.graphics(), &balanced);
            app.ui.open_graphics_menu = true;
        },
        // Long enough for the menu to have faded all the way in.
        24,
    ) else {
        return;
    };
    save(&switched, "editor_graphics_menu.png");
    // The left of the scene view, clear of the menu: pixels the switches changed.
    let mut changed = 0;
    for y in (150..480).step_by(2) {
        for x in (240..800).step_by(2) {
            let (a, b) = (plain.pixel(x, y), switched.pixel(x, y));
            if a.iter().zip(&b).any(|(a, b)| a.abs_diff(*b) > 6) {
                changed += 1;
            }
        }
    }
    eprintln!("{changed} of the view's sampled pixels differ under the switches");
    assert!(
        changed > 200,
        "the project's graphics switches changed {changed} pixels of the view: they did not reach the renderer"
    );
    // Handed back to the scenes, the view is the scene's own again.
    let Some(back) = render(
        |app| {
            app.editor
                .set_graphics(GraphicsSection::parse_arg("balanced").unwrap())
                .unwrap();
            app.editor.set_graphics(GraphicsSection::default()).unwrap();
        },
        6,
    ) else {
        return;
    };
    assert!(
        back.rgba8 == plain.rgba8,
        "with every switch handed back, the frame is the one the scene draws"
    );
}

/// A prefab instance's overridden property is marked in the inspector, and the content
/// browser shows a folder of textures as the textures themselves.
#[test]
fn overrides_are_marked_and_textures_show_themselves() {
    let Some(image) = render(
        |app| {
            let crate3 = app
                .editor
                .hierarchy()
                .into_iter()
                .find(|row| row.label == "Crate3")
                .map(|row| row.entity)
                .unwrap();
            app.editor.select(Some(crate3));
            app.editor
                .modify(crate3, "Roughness", None, |desc| {
                    desc.material
                        .as_mut()
                        .expect("the crate has a material")
                        .roughness = 0.25;
                })
                .unwrap();
            app.ui.content_dir = Some(app.editor.asset_root().join("textures"));
        },
        // Long enough for the thumbnail's worker to have decoded it.
        40,
    ) else {
        return;
    };
    save(&image, "editor_overrides.png");
}

/// Scene Settings with a weather card, and the day's arc over the viewport.
///
/// The demo level has no `environment.weather`, which is the point of giving it one here: the
/// card's empty state is what most scenes get, and the one picture worth keeping is of a scene
/// that has weather, with the sun's path drawn because the card is on screen.
#[test]
fn the_weather_card_draws_with_the_days_arc() {
    use ackee_editor::Tab;
    use ackee_engine::scene::format::WeatherDesc;

    // Taller than the usual shot: the environment's two dozen rows come first in the panel,
    // and at 720 the weather card is below the fold in the picture (though not in the editor,
    // which scrolls). The assertion below is about the band the card lands in, so the height
    // and that band go together.
    let Some(image) = render_sized(
        [1280, 1600],
        |app| {
            let mut environment = app.editor.environment();
            environment.weather = Some(WeatherDesc {
                time_of_day: 8.5,
                cloud_cover: 0.35,
                wetness: 0.2,
                ..Default::default()
            });
            app.editor.set_environment(environment, None).unwrap();
            assert!(
                app.editor.weather().is_some(),
                "the scene's weather reaches the world"
            );
            let scene = app
                .dock
                .find_tab(&Tab::Scene)
                .expect("Scene Settings is docked");
            let _ = app.dock.set_active_tab(scene);
        },
        // Two would do: the first frame draws the card, the arc follows it. Four leaves room
        // for the panel's own layout to settle.
        4,
    ) else {
        return;
    };
    save(&image, "editor_weather.png");
    // The Scene Settings panel, on the right of the default layout, has the card in it.
    let panel = distinct_colors(&image, 960..1270, 1040..1560);
    assert!(panel > 4, "the weather card drew ({panel} colors)");
}

/// Scene Settings with the Upscaling card, the scene set to FSR at Balanced: the card draws,
/// and the viewport previews the upscaler -- it draws the scene below its own size.
#[test]
fn the_upscaling_card_draws_and_the_viewport_upscales() {
    use ackee_editor::Tab;
    use ackee_engine::render::Renderer;
    use ackee_engine::scene::format::{AntiAliasingDesc, UpscalerQualityDesc};

    let mut sizes = None;
    // As tall as the weather card's picture, and for the same reason: the environment's rows
    // come first in the panel.
    let Some(image) = render_sized(
        [1280, 1600],
        |app| {
            let mut environment = app.editor.environment();
            environment.anti_aliasing = AntiAliasingDesc::Fsr;
            environment.upscaler_quality = UpscalerQualityDesc::Balanced;
            environment.sharpness = 0.5;
            app.editor.set_environment(environment, None).unwrap();
            let scene = app
                .dock
                .find_tab(&Tab::Scene)
                .expect("Scene Settings is docked");
            let _ = app.dock.set_active_tab(scene);
        },
        4,
    ) else {
        return;
    };
    save(&image, "editor_upscaling.png");
    let panel = distinct_colors(&image, 960..1270, 700..1400);
    assert!(panel > 4, "the upscaling card drew ({panel} colors)");

    // The same editor again, to read its renderer after a few frames of FSR.
    let Some(_) = render_sized(
        [1280, 720],
        |app| {
            let mut environment = app.editor.environment();
            environment.anti_aliasing = AntiAliasingDesc::Fsr;
            environment.upscaler_quality = UpscalerQualityDesc::Performance;
            app.editor.set_environment(environment, None).unwrap();
            app.render_scene();
            let renderer = app.editor.world().resource::<Renderer>().unwrap();
            sizes = Some((renderer.render_size(), renderer.size()));
        },
        1,
    ) else {
        return;
    };
    let (render, output) = sizes.expect("the setup ran");
    assert_eq!(
        (render.0 * 2, render.1 * 2),
        output,
        "Performance draws the viewport at half its size on each axis"
    );
}

/// The command palette draws over the editor, and its rows do what they say.
#[test]
fn the_command_palette_runs_what_it_lists() {
    use ackee_editor::{Command, PaletteAction, Tab};

    let Some(image) = render(
        |app| {
            let before = app.editor.hierarchy().len();
            app.run_palette(PaletteAction::Create(ackee_editor_core::Preset::PointLight));
            assert_eq!(app.editor.hierarchy().len(), before + 1, "created a light");
            app.run_palette(PaletteAction::Run(Command::Undo));
            assert_eq!(app.editor.hierarchy().len(), before, "and undid it");

            app.run_palette(PaletteAction::Run(Command::RotateTool));
            assert_eq!(app.ui.gizmo_kind, ackee_editor::GizmoKind::Rotate);

            // The debugger sits behind the content browser until something shows it.
            app.run_palette(PaletteAction::Show(Tab::Debugger));
            assert!(app.dock.find_tab(&Tab::Debugger).is_some());

            app.toggle_palette();
            app.ui.palette.as_mut().unwrap().set_query("point");
        },
        // Long enough for the palette to have faded in.
        20,
    ) else {
        return;
    };
    save(&image, "editor_palette.png");
    // The palette's panel is lighter than the dimmed editor around it.
    let panel = image.pixel(640, 110);
    let beside = image.pixel(60, 110);
    assert!(
        panel[..3].iter().map(|&c| u32::from(c)).sum::<u32>()
            > beside[..3].iter().map(|&c| u32::from(c)).sum::<u32>(),
        "the palette stands out from the backdrop: {panel:?} against {beside:?}"
    );
}

/// The debugger panel with a graph stopped at a breakpoint: a call stack, live variables
/// and the breakpoint, drawn from a real pause.
#[test]
fn the_debugger_draws_a_paused_graph() {
    use ackee_editor_core::graph_debug::{GraphBreakpoint, GraphSection};

    // A private copy of the project: breakpoints are saved into it.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("target/ackee-test-scratch/editor-ui/debugger-shot");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&root.join("samples/demo_assets"), &dir.join("demo_assets"));
    copy_dir(&root.join("samples/demo_graph"), &dir.join("demo_graph"));
    let options = EditorOptions {
        project: Some(dir.join("demo_graph")),
        ..Default::default()
    };
    let setup = |app: &mut EditorApp| {
        app.editor.set_graph_breakpoint(
            GraphBreakpoint {
                graph: "demo_graph.ScoreManager".into(),
                section: GraphSection::EventGraph("EventGraph".into()),
                node: 6,
            },
            true,
        );
        let graph = app
            .editor
            .graph_files()
            .into_iter()
            .map(|(_, path)| path)
            .find(|path| path.ends_with("ScoreManager.graph.ron"))
            .unwrap();
        app.open_graph(&graph).unwrap();
        app.toggle_play();
    };
    match ackee_editor::screenshot(options, [1600, 900], 8, LogBuffer::new(100), setup) {
        Ok(image) => save(&image, "editor_debugger.png"),
        Err(error)
            if error.contains("no suitable GPU adapter")
                && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU test: {error}");
        }
        Err(error) => panic!("{error}"),
    }
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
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

/// The scene view looking straight down (the Top view, orthographic) with its stats in the
/// corner, a crate selected and the north wall hidden.
#[test]
fn the_scene_view_looks_down_an_axis_with_its_stats() {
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
            let wall = find(app, "WallNorth");
            app.editor.set_hidden(&[wall], true);
            let crate1 = find(app, "Crate1");
            app.editor.select(Some(crate1));
            app.editor
                .camera
                .set_view_angle(ackee_editor_core::ViewAngle::Top);
            app.editor.camera.focus = ackee_engine::core::math::Vec3::ZERO;
            app.editor.camera.distance = 40.0;
            app.ui.show.stats = true;
        },
        4,
    ) else {
        return;
    };
    save(&image, "editor_top_view.png");
    let viewport = distinct_colors(&image, 360..920, 160..460);
    assert!(viewport > 20, "the level from above ({viewport} colors)");
}

/// Hiding everything leaves the scene view with the sky and the grid: the renderer skips
/// hidden entities rather than only the editor's overlays doing so.
#[test]
fn hidden_entities_are_not_drawn() {
    let shown = render(|_| {}, 4);
    let Some(shown) = shown else {
        return;
    };
    let hidden = render(
        |app| {
            app.editor.select_all();
            app.editor.hide_selection();
            app.ui.show.grid = false;
        },
        4,
    )
    .expect("rendered once already");
    save(&hidden, "editor_all_hidden.png");
    let (before, after) = (
        distinct_colors(&shown, 360..920, 160..460),
        distinct_colors(&hidden, 360..920, 160..460),
    );
    assert!(
        after * 4 < before,
        "hiding everything empties the view: {before} colors before, {after} after"
    );
}

/// Three crates selected: the inspector says its edits go to all of them.
#[test]
fn the_inspector_shows_a_multiple_selection() {
    let Some(image) = render(
        |app| {
            let crates: Vec<_> = app
                .editor
                .hierarchy()
                .into_iter()
                .filter(|row| row.label.starts_with("Crate"))
                .map(|row| row.entity)
                .collect();
            assert_eq!(crates.len(), 4);
            app.editor.set_selection(crates);
        },
        4,
    ) else {
        return;
    };
    save(&image, "editor_multi_select.png");
    let inspector = distinct_colors(&image, 1010..1270, 100..400);
    assert!(inspector > 4, "the inspector draws ({inspector} colors)");
}

/// The content browser searching every folder, under the Editor Preferences window.
#[test]
fn the_content_browser_searches_and_preferences_open() {
    let Some(image) = render(
        |app| {
            app.ui.content_search = "crate".into();
            app.ui.dialog = Some(ackee_editor::Dialog::Preferences);
        },
        // Long enough for the window to have faded in.
        20,
    ) else {
        return;
    };
    save(&image, "editor_search_preferences.png");
    let content = distinct_colors(&image, 400..1000, 560..700);
    assert!(content > 4, "the search found something ({content} colors)");
}

/// The Place Actors panel in front of the hierarchy, a preset placed from it.
#[test]
fn a_panel_opened_into_a_full_tab_bar_is_scrolled_into_view() {
    use ackee_editor::Tab;

    // A dozen panels into the bottom dock, more than its tab bar is wide: each lands at the
    // bar's end, past its right edge, and the last is the one in front.
    let Some(image) = render(
        |app| {
            let content = app.dock.find_tab(&Tab::Content).unwrap();
            app.dock.set_focused_node_and_surface(content.node_path());
            for tab in [
                Tab::Timeline,
                Tab::Network,
                Tab::Audio,
                Tab::Tiles,
                Tab::FindInGraphs,
                Tab::Pipeline,
                Tab::SourceControl,
                Tab::World,
                Tab::Procedural,
            ] {
                app.show_tab(tab);
            }
        },
        6,
    ) else {
        return;
    };
    save(&image, "editor_tabs_revealed.png");
    // The tab in front wears the panel's colour; the bar around it is a shade darker. Some
    // row of the bottom dock's bar has a run of the panel's colour in it: the tab opened
    // last, in view.
    let panel = [0x1B, 0x17, 0x13];
    let window = [0x14, 0x11, 0x0E];
    let shown = (500..560).any(|y| {
        let (mut fronts, mut bars) = (0, 0);
        for x in 240..1000 {
            let pixel = image.pixel(x, y);
            if pixel[..3] == panel {
                fronts += 1;
            } else if pixel[..3] == window {
                bars += 1;
            }
        }
        fronts > 40 && bars > 200
    });
    assert!(
        shown,
        "the panel opened last is not in view in its dock's tab bar: it was left past the edge"
    );
}

#[test]
fn the_place_actors_panel_lists_presets() {
    let Some(image) = render(
        |app| {
            app.show_tab(ackee_editor::Tab::Place);
            app.create_preset(ackee_editor_core::Preset::RectLight);
        },
        6,
    ) else {
        return;
    };
    save(&image, "editor_place.png");
    let panel = distinct_colors(&image, 10..220, 100..500);
    assert!(panel > 4, "the panel lists presets ({panel} colors)");
}

/// The view modes Unreal's viewport has beside Lit: only the light on grey surfaces, and the
/// scene's edges.
#[test]
fn lighting_only_and_wireframe_views() {
    let Some(lighting) = render(
        |app| app.ui.debug_view = ackee_engine::render::DebugView::LightingOnly,
        4,
    ) else {
        return;
    };
    save(&lighting, "editor_lighting_only.png");
    let wireframe = render(|app| app.ui.wireframe = true, 4).expect("rendered once already");
    save(&wireframe, "editor_wireframe.png");
    let lit = render(|_| {}, 4).expect("rendered once already");
    // Grey surfaces: the lit view's colored floor and crates are gone, so the view is nearer
    // to grey than the lit one.
    let saturation = |image: &ImageData| {
        let mut total = 0u32;
        for y in (160..460).step_by(9) {
            for x in (360..920).step_by(9) {
                let p = image.pixel(x, y);
                let (max, min) = (p[..3].iter().max().unwrap(), p[..3].iter().min().unwrap());
                total += u32::from(max - min);
            }
        }
        total
    };
    assert!(
        saturation(&lighting) * 2 < saturation(&lit),
        "lighting only is grey: {} against {}",
        saturation(&lighting),
        saturation(&lit)
    );
    let lines = distinct_colors(&wireframe, 360..920, 160..460);
    assert!(lines > 3, "edges over the background ({lines} colors)");
}

/// Four views, as Unreal's 4-up: the rendered scene view and Top, Front and Side wireframes.
#[test]
fn four_views_split_the_scene_view() {
    let Some(image) = render(
        |app| {
            app.ui.layout = ackee_editor::ViewLayout::Four;
            let crate1 = app
                .editor
                .hierarchy()
                .into_iter()
                .find(|row| row.label == "Crate1")
                .unwrap()
                .entity;
            app.editor.select(Some(crate1));
        },
        4,
    ) else {
        return;
    };
    save(&image, "editor_four_views.png");
    // The top-right pane is a wireframe: dark, with lines on it.
    let pane = distinct_colors(&image, 640..990, 150..300);
    assert!(pane > 3, "a wireframe view ({pane} colors)");
}

/// The preferences' keyboard page: every command with its shortcut, one of them changed.
#[test]
fn the_keyboard_preferences_list_every_command() {
    let Some(image) = render_sized(
        [1280, 900],
        |app| {
            app.ui
                .prefs
                .keys
                .insert("Measure Tool".into(), "Ctrl+Shift+M".into());
            app.ui.prefs_keyboard = true;
            app.ui.dialog = Some(ackee_editor::Dialog::Preferences);
        },
        20,
    ) else {
        return;
    };
    save(&image, "editor_keyboard.png");
}

/// The Material tab: the demo's gold on a sphere, and its properties.
#[test]
fn the_material_editor_previews_a_material() {
    let Some(image) = render(
        |app| {
            let gold = demo_scene()
                .parent()
                .unwrap()
                .join("materials/gold.material.ron");
            app.ui.material.open(&app.editor, &gold).unwrap();
            app.show_tab(ackee_editor::Tab::Material);
        },
        12,
    ) else {
        return;
    };
    save(&image, "editor_material.png");
    assert!(
        distinct_colors(&image, 1015..1270, 150..420) > 20,
        "the preview shows the material"
    );
}

/// Show ▸ Colour Vision (Phase 59e): the scene view as protanopia sees it, through the game's
/// own filter, so the reds and greens it can't tell apart draw closer together.
#[test]
fn the_colour_vision_preview_filters_the_view() {
    let Some(normal) = render(|_| {}, 4) else {
        return;
    };
    let simulated = render(|app| app.ui.show.color_vision = 1, 4).expect("rendered once already");
    save(&simulated, "editor_protanopia.png");
    // How far apart red and green are over the view, on average.
    let red_green = |image: &ImageData| {
        let mut sum = 0.0;
        let mut count = 0.0;
        for y in (160..460).step_by(3) {
            for x in (360..920).step_by(3) {
                let [r, g, _, _] = image.pixel(x, y);
                sum += (f64::from(r) - f64::from(g)).abs();
                count += 1.0;
            }
        }
        sum / count
    };
    let (before, after) = (red_green(&normal), red_green(&simulated));
    assert!(
        after < before * 0.9,
        "red and green should draw closer: {before:.2} as is, {after:.2} simulated"
    );
}

/// The Systems panel (Phase 26) with a module's systems loaded: each one's stage, layer, queries,
/// resources and ordering.
#[test]
fn the_systems_panel_lists_a_modules_systems() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = root.join("target/ackee-test-modules/data_a");
    let status = std::process::Command::new(env!("CARGO"))
        .args(["build", "-p", "data_rust", "--target-dir"])
        .arg(&target)
        .env("ACKEE_DATA_VARIANT", "a")
        .current_dir(&root)
        .status()
        .expect("cargo runs");
    assert!(status.success(), "building data_rust failed");
    let module = target.join("debug").join(format!(
        "{}data_rust{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let options = EditorOptions {
        scene: Some(demo_scene()),
        modules: vec![module],
        ..Default::default()
    };
    let mut listed = Vec::new();
    let mut resources = Vec::new();
    let setup = |app: &mut EditorApp| {
        use ackee_editor::Tab;
        if app.dock.find_tab(&Tab::Systems).is_none() {
            app.dock.push_to_focused_leaf(Tab::Systems);
        }
        let found = app.dock.find_tab(&Tab::Systems).unwrap();
        let _ = app.dock.set_active_tab(found);
        listed = app.editor.module_systems();
        resources = app.editor.module_resources();
    };
    let image = match ackee_editor::screenshot(options, [1280, 900], 4, LogBuffer::new(100), setup)
    {
        Ok(image) => image,
        Err(error)
            if error.contains("no suitable GPU adapter")
                && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU test: {error}");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    save(&image, "editor_systems.png");
    let labels: Vec<_> = listed
        .iter()
        .map(|row| row.summary.label.as_str())
        .collect();
    assert!(labels.contains(&"data_rust.decay"), "{labels:?}");
    // Every system has its layer in the game's schedule, even while editing.
    assert!(listed.iter().all(|row| row.layer.is_some()), "{listed:?}");
    let decay = listed
        .iter()
        .find(|r| r.summary.label == "data_rust.decay")
        .unwrap();
    let count = listed
        .iter()
        .find(|r| r.summary.label == "data_rust.count")
        .unwrap();
    assert!(
        decay.layer.unwrap().0 < count.layer.unwrap().0,
        "count runs after decay"
    );
    // The module's resource is listed below the systems, with its fields.
    let tally = resources
        .iter()
        .find(|r| r.name == "data_rust.Tally")
        .expect("Tally listed");
    let fields: Vec<_> = tally
        .fields
        .iter()
        .map(|(f, _, _)| f.name.as_str())
        .collect();
    assert_eq!(fields, ["changed", "spawned", "capped"]);
    // The panel drew something: the bottom dock is not one flat colour.
    assert!(distinct_colors(&image, 0..1280, 600..900) > 8);
}
