//! The Ackee Editor: a docked egui interface over [`ackee_editor_core`].
//!
//! Panels: viewport (scene and game cameras, gizmos, picking, asset drops), hierarchy,
//! inspector (engine components and reflected C++/Rust gameplay properties), content
//! browser, console and scene settings, plus play-in-editor (alone, or as a server with
//! client worlds in their own viewports and a Network panel), undo/redo and project
//! settings, and the graph editor for visual scripts (with the graph debugger). Run it with
//! `ackee edit <project>`.

mod app;
mod console;
mod content;
mod gpu;
mod graph;
mod hierarchy;
mod inspector;
#[cfg(target_os = "macos")]
mod macos;
mod network;
mod profiler;
mod settings;
mod viewport;
mod window;

use std::time::Duration;

pub use app::{ClientView, EditorApp, GizmoKind, Tab, ViewCamera};
pub use graph::{GraphTab, GraphTabs, View as GraphView};
pub use window::run;

/// The shortcut prefix this platform's users expect: `Cmd` on macOS, `Ctrl` elsewhere.
///
/// The shortcuts themselves are egui's `Modifiers::COMMAND`, which already means the Cmd key
/// on macOS; this is only for the labels next to menu entries and in hover text.
pub const COMMAND_KEY: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

/// A shortcut label such as `Ctrl+S` or `Cmd+Shift+Z`, written with this platform's command key.
pub fn shortcut_label(keys: &str) -> String {
    format!("{COMMAND_KEY}+{keys}")
}

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::asset::ImageData;
use ackee_engine::core::log::LogBuffer;
use ackee_engine::ecs::World;
use ackee_engine::render::{Renderer, read_texture, wgpu};

/// The editor's look: egui's dark theme with a little more room.
pub fn style(context: &egui::Context) {
    context.set_visuals(egui::Visuals::dark());
    context.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.button_padding = egui::vec2(6.0, 3.0);
    });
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
    let renderer = pollster::block_on(Renderer::headless(640, 360)).map_err(|e| e.to_string())?;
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
    world.insert_resource(renderer);
    let editor = Editor::new(world, options)?;
    let mut app = EditorApp::new(editor, log);
    setup(&mut app);

    let context = egui::Context::default();
    style(&context);
    let step = Duration::from_secs_f64(1.0 / 60.0);
    for frame in 0..frames.max(1) {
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
    read_texture(painter.device(), painter.queue(), &target).map_err(|e| e.to_string())
}
