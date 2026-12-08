//! The Ackee Editor: a docked egui interface over [`ackee_editor_core`].
//!
//! Panels: viewport (scene and game cameras, gizmos, picking, asset drops), hierarchy,
//! inspector (engine components and reflected C++/Rust gameplay properties), content
//! browser, console, history and scene settings, plus play-in-editor (alone, or as a server with
//! client worlds in their own viewports and a Network panel), undo/redo and project
//! settings, and the graph editor for visual scripts (with the graph debugger). Run it with
//! `ackee edit <project>`.

mod animation;
mod app;
mod asset;
mod asset_db;
mod audio;
mod character;
mod console;
mod content;
mod curve_widget;
mod debugger;
mod dock_style;
mod effects;
mod extension_ui;
mod frame_debugger;
mod gameplay;
mod gpu;
mod graph;
mod graph_find;
mod graphics;
mod help;
mod hierarchy;
mod history;
mod import;
mod inspector;
mod keymap;
pub mod launcher;
mod level;
mod level_design;
mod library;
mod material;
mod model;
mod network;
mod palette;
mod particles;
mod pipeline;
mod place;
mod prefs;
mod problems;
mod procedural;
mod profiler;
pub mod project_picture;
mod sequencer;
mod settings;
mod sky;
mod source_control;
mod systems_panel;
mod terrain;
mod thumbnails;
mod tiles;
mod timeline;
mod ui_designer;
mod viewport;
mod water;
mod weather_map;
mod window;
mod world_panel;

use std::time::Duration;

// The theme, the icons and the shared widgets live in `ackee_ui_kit`, so that the Ackee
// Launcher has them too (Phase 93c); here they keep the paths they always had.
pub use ackee_ui_kit::{icons, widgets};

/// The editor's look: the kit's Workbench theme, and the dock's style made from it, which
/// needs `egui_dock` and so stays here.
pub mod theme {
    pub use crate::dock_style::dock;
    pub use ackee_ui_kit::theme::*;
}

pub use app::{ClientView, Dialog, EditorApp, GizmoKind, PendingAction, Tab, ViewCamera};
pub use graph::{GraphTab, GraphTabs, View as GraphView};
pub use library::{LibraryPanel, SharedFetch};
pub use palette::{Action as PaletteAction, Command, Palette};
pub use viewport::ViewLayout;
pub use window::{Launch, run, run_with_launch, run_with_mcp};

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::asset::ImageData;
use ackee_engine::core::log::LogBuffer;
use ackee_engine::ecs::World;
use ackee_engine::render::{Renderer, read_texture, wgpu};

/// The editor's look: the Workbench theme (see [`theme`]).
pub fn style(context: &egui::Context) {
    theme::apply(context);
}

/// Renders the editor without a window, as it looks after `frames` frames, into an
/// image of `size` pixels. `setup` runs once the editor is open (to select something,
/// start playing, and so on).
pub fn screenshot(
    options: EditorOptions,
    size: [u32; 2],
    frames: u32,
    log: LogBuffer,
    setup: impl FnOnce(&mut EditorApp),
) -> Result<ImageData, String> {
    let mut renderer =
        pollster::block_on(Renderer::headless(640, 360)).map_err(|e| e.to_string())?;
    // The editor shows every texture whole, whatever a game's budget says (Phase 28i).
    renderer.set_texture_streaming_allowed(false);
    // egui writes gamma-encoded colors into non-sRGB targets, so the bytes are ready for PNG.
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    let mut painter = gpu::UiPainter::new(&renderer, FORMAT);
    let target = renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee editor screenshot"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());

    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let editor = Editor::new(world, options)?;
    let mut app = EditorApp::new(editor, log);
    // A picture for the docs shows the editor as it ships, not as its last user left it.
    app.dock = app::default_layout();
    // And is the same picture every time: nothing in it is still on its way from a thread.
    app.ui.offscreen = true;
    // And the default preferences, so a project's own don't change the picture.
    app.ui.prefs = prefs::Preferences::default();
    app.apply_preferences();
    setup(&mut app);

    let context = egui::Context::default();
    style(&context);
    let step = Duration::from_secs_f64(1.0 / 60.0);
    for frame in 0..frames.max(1) {
        app.sync_device_preview();
        app.update(step);
        let texture = app.sync_viewport_texture(&mut painter);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0] as f32, size[1] as f32),
            )),
            time: Some(f64::from(frame) / 60.0),
            predicted_dt: step.as_secs_f32(),
            focused: true,
            ..Default::default()
        };
        let output = context.run_ui(input, |ui| app.ui(ui, texture));
        app.render_scene();
        app.sync_viewport_texture(&mut painter);
        painter.paint(&context, output, &view, size);
        app.editor.end_frame();
    }
    // A scene saved on the way (by `setup`) has its project's picture on disk before this
    // returns, as it has before a window closes.
    app.finish_project_picture();
    if app.ui.device_pixels && app.device_preview().is_some() {
        // A store screenshot (Phase 100A26): the game's own picture at the device's pixels,
        // without the editor or the device's body around it.
        return app
            .editor
            .world()
            .resource::<Renderer>()
            .ok_or_else(|| "the editor has no renderer".to_owned())?
            .read_pixels()
            .map_err(|e| e.to_string());
    }
    read_texture(painter.device(), painter.queue(), &target).map_err(|e| e.to_string())
}
