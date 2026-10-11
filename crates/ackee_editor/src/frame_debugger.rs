//! The frame debugger panel (Phase 47c): the last frame's passes in order with their GPU
//! times, a texture or buffer a pass read or wrote as that pass left it (transient and
//! imported textures, the depth buffers and shadow maps among them, and buffers the graph
//! declares with theirs), and a RenderDoc capture.

use ackee_engine::core::profile;
use ackee_engine::render::graph::{PassInspect, ResourceKind};
use ackee_engine::render::{PassView, Renderer};
use egui::RichText;

use crate::app::UiState;
use crate::icons::Icon;
use crate::widgets::{self, ButtonKind};

/// What the panel keeps between frames, in egui's memory.
#[derive(Clone, Default)]
struct Shown {
    inspect: Option<PassInspect>,
    image: Option<(PassInspect, egui::TextureHandle, String)>,
    /// A buffer's first bytes, and its whole size.
    buffer: Option<(PassInspect, std::sync::Arc<Vec<u8>>, u64)>,
    error: Option<String>,
}

/// How many 16-byte rows of a buffer the panel lists.
const BUFFER_ROWS: usize = 256;

/// A buffer's bytes, a row of 16 to a line: the offset, the bytes in hex, and the four 32-bit
/// words read as unsigned integers and as floats, which is what most buffers hold.
fn buffer_rows(ui: &mut egui::Ui, bytes: &[u8]) {
    egui::ScrollArea::vertical()
        .id_salt("frame debugger buffer")
        .max_height(360.0)
        .show(ui, |ui| {
            egui::Grid::new("frame debugger buffer grid")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    ui.label(RichText::new("Offset").strong());
                    ui.label(RichText::new("Bytes").strong());
                    ui.label(RichText::new("u32").strong());
                    ui.label(RichText::new("f32").strong());
                    ui.end_row();
                    for (row, chunk) in bytes.chunks(16).take(BUFFER_ROWS).enumerate() {
                        ui.monospace(format!("{:06x}", row * 16));
                        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                        ui.monospace(hex.join(" "));
                        let (words, _) = chunk.as_chunks::<4>();
                        ui.monospace(
                            words
                                .iter()
                                .map(|w| u32::from_le_bytes(*w).to_string())
                                .collect::<Vec<_>>()
                                .join(" "),
                        );
                        ui.monospace(
                            words
                                .iter()
                                .map(|w| format!("{:.4}", f32::from_le_bytes(*w)))
                                .collect::<Vec<_>>()
                                .join(" "),
                        );
                        ui.end_row();
                    }
                });
        });
}

pub fn show(ui: &mut egui::Ui, editor: &mut ackee_editor_core::Editor, state: &mut UiState) {
    let id = egui::Id::new("frame debugger");
    let mut shown: Shown = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let Some(renderer) = editor.world_mut().resource_mut::<Renderer>() else {
        widgets::empty_state(
            ui,
            Icon::Chart,
            "No renderer",
            "The frame debugger reads the viewport's renderer.",
        );
        return;
    };

    // A copy the last frame made, turned into a picture or a table of bytes.
    if let Some(result) = renderer.read_pass_capture() {
        match result {
            Ok(PassView::Image(capture)) => {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [capture.image.width as usize, capture.image.height as usize],
                    &capture.image.rgba8,
                );
                let texture = ui.ctx().load_texture(
                    "frame debugger capture",
                    image,
                    egui::TextureOptions::NEAREST,
                );
                let format = format!(
                    "{:?}, {}×{}",
                    capture.format, capture.image.width, capture.image.height
                );
                shown.image = Some((capture.inspect, texture, format));
                shown.buffer = None;
                shown.error = None;
            }
            Ok(PassView::Buffer(capture)) => {
                shown.buffer = Some((
                    capture.inspect,
                    std::sync::Arc::new(capture.bytes),
                    capture.size,
                ));
                shown.image = None;
                shown.error = None;
            }
            Err(error) => shown.error = Some(error),
        }
    }

    ui.horizontal(|ui| {
        let loaded = Renderer::renderdoc_loaded();
        let button = ui.add_enabled_ui(loaded, |ui| {
            widgets::button(
                ui,
                Some(Icon::Chart),
                "Capture in RenderDoc",
                ButtonKind::Normal,
            )
        });
        let button = button.inner.on_disabled_hover_text(
            "Start the editor from RenderDoc (Launch Application) to capture frames",
        );
        if button.clicked() && renderer.capture_renderdoc_frame() {
            state.notify("RenderDoc captures the next frame");
        }
        if shown.inspect.is_some() && ui.button("Stop inspecting").clicked() {
            shown.inspect = None;
            shown.image = None;
            shown.buffer = None;
            renderer.inspect_pass(None);
        }
    });

    let passes = renderer.frame_passes();
    if passes.is_empty() {
        widgets::empty_state(
            ui,
            Icon::Chart,
            "No frame drawn yet",
            "The passes appear once the viewport has drawn a frame.",
        );
        ui.data_mut(|d| d.insert_temp(id, shown));
        return;
    }
    // GPU times by pass from the profiler's last frame, while it records.
    let times: Vec<(String, f64)> = profile::last_frame()
        .map(|frame| {
            frame
                .scopes
                .iter()
                .filter(|s| s.thread == profile::GPU_THREAD)
                .map(|s| (s.name.to_string(), s.duration.as_secs_f64() * 1000.0))
                .collect()
        })
        .unwrap_or_default();
    if times.is_empty() {
        ui.label(RichText::new("Press Record in the Profiler for each pass's GPU time.").weak());
    }

    let mut asked = None;
    ui.columns(2, |columns| {
        egui::ScrollArea::vertical()
            .id_salt("frame debugger passes")
            .show(&mut columns[0], |ui| {
                egui::Grid::new("frame debugger grid")
                    .striped(true)
                    .num_columns(3)
                    .show(ui, |ui| {
                        ui.label(RichText::new("Pass").strong());
                        ui.label(RichText::new("GPU").strong());
                        ui.label(RichText::new("Textures").strong());
                        ui.end_row();
                        let mut group = "";
                        for pass in &passes {
                            if pass.group != group {
                                group = pass.group;
                                ui.label(RichText::new(group).weak().small());
                                ui.end_row();
                            }
                            ui.label(pass.name);
                            match times.iter().find(|(name, _)| name == pass.name) {
                                Some((_, ms)) => ui.label(format!("{ms:.3} ms")),
                                None => ui.label("–"),
                            };
                            ui.horizontal_wrapped(|ui| {
                                for (texture, written) in pass
                                    .reads
                                    .iter()
                                    .map(|t| (t, false))
                                    .chain(pass.writes.iter().map(|t| (t, true)))
                                {
                                    let mark = match texture.kind {
                                        ResourceKind::Transient => "",
                                        ResourceKind::Imported => " (imported)",
                                        ResourceKind::Buffer => " (buffer)",
                                        ResourceKind::Declared => " (data)",
                                    };
                                    let text = format!(
                                        "{}{}{mark}",
                                        if written { "→ " } else { "" },
                                        texture.name
                                    );
                                    let inspect = PassInspect {
                                        pass: pass.name.to_owned(),
                                        texture: texture.name.to_owned(),
                                    };
                                    let selected = shown.inspect.as_ref() == Some(&inspect);
                                    if texture.inspectable {
                                        if ui.selectable_label(selected, text).clicked() {
                                            asked = Some(inspect);
                                        }
                                    } else {
                                        ui.label(RichText::new(text).weak()).on_hover_text(
                                            texture.why_not.unwrap_or("The graph can't copy it"),
                                        );
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    });
            });
        let ui = &mut columns[1];
        if let Some(error) = &shown.error {
            ui.colored_label(crate::theme::STOP, error);
        }
        match (&shown.image, &shown.buffer) {
            (Some((inspect, texture, format)), _) => {
                ui.label(format!(
                    "{} after {} ({format})",
                    inspect.texture, inspect.pass
                ));
                let size = texture.size_vec2();
                let scale = (ui.available_width() / size.x).min(1.0);
                ui.image((texture.id(), size * scale));
            }
            (None, Some((inspect, bytes, size))) => {
                ui.label(format!(
                    "{} after {} ({} of {size} bytes)",
                    inspect.texture,
                    inspect.pass,
                    bytes.len()
                ));
                buffer_rows(ui, bytes);
            }
            (None, None) => {
                ui.label(
                    RichText::new("Click a texture or buffer to see it as its pass left it.")
                        .weak(),
                );
            }
        }
    });
    if let Some(inspect) = asked {
        renderer.inspect_pass(Some(inspect.clone()));
        shown.inspect = Some(inspect);
    }
    ui.data_mut(|d| d.insert_temp(id, shown));
}
