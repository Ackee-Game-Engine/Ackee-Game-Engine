//! The Material tab: a material file on a sphere, a cube or a plane (drag to turn it), and
//! every one of its properties. Changes show in the preview at once; Save writes the file as
//! an undo step, and the scene's entities that use it pick it up; Revert goes back to the
//! file; Assign puts it on the selected entities.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::material_editor::{MaterialPreview, PreviewShape};
use ackee_engine::scene::format::MaterialDesc;
use egui::{RichText, Sense};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// The material open in the tab.
#[derive(Debug, Default)]
pub struct MaterialPanel {
    /// The file, while one is open.
    pub path: Option<PathBuf>,
    /// The material being edited, and as the file has it.
    pub desc: MaterialDesc,
    pub saved: MaterialDesc,
    pub shape: PreviewShape,
    pub preview: Option<MaterialPreview>,
    /// The preview's picture, registered with egui.
    pub texture: Option<egui::TextureId>,
}

impl MaterialPanel {
    pub fn is_dirty(&self) -> bool {
        self.path.is_some() && self.desc != self.saved
    }

    /// Opens a material file, with a preview lit like the scene.
    pub fn open(&mut self, editor: &Editor, path: &Path) -> Result<(), String> {
        let path =
            &ackee_project::normalize(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        let desc = editor.load_material_file(path)?;
        *self = Self {
            path: Some(path.to_path_buf()),
            saved: desc.clone(),
            desc,
            shape: self.shape,
            preview: Some(editor.material_preview()),
            texture: None,
        };
        Ok(())
    }

    /// Brings the preview up to date and draws it (the editor does this after the scene).
    pub fn render(&mut self) -> Result<(), String> {
        let Some(preview) = &mut self.preview else {
            return Ok(());
        };
        preview.show(&self.desc, self.shape);
        preview.render(384)
    }
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let Some(path) = state.material.path.clone() else {
        widgets::empty_state(
            ui,
            Icon::Sphere,
            "No material open",
            "Double-click a material in the Content panel, or right-click a folder there for \
             New Material.",
        );
        return;
    };
    let root = editor.asset_root().to_path_buf();
    let name = path
        .strip_prefix(&root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    let dirty = state.material.is_dirty();
    ui.horizontal(|ui| {
        widgets::icon(ui, Icon::Sphere, theme::ACCENT);
        ui.label(RichText::new(&name).monospace().strong());
        if dirty {
            widgets::dot(ui, theme::ACCENT);
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let editing = editor.is_editing();
        if ui
            .add_enabled_ui(dirty && editing, |ui| {
                widgets::button(ui, Some(Icon::File), "Save", ButtonKind::Accent)
            })
            .inner
            .on_hover_text("Write the file (an undo step); the scene's copies update")
            .clicked()
        {
            let result = editor.save_material_file(&path, &state.material.desc);
            if state.report(result).is_some() {
                state.material.saved = state.material.desc.clone();
                state.notify(format!("Saved {name}"));
            }
        }
        if ui
            .add_enabled_ui(dirty, |ui| {
                widgets::button(ui, Some(Icon::Undo), "Revert", ButtonKind::Normal)
            })
            .inner
            .on_hover_text("Back to what the file says")
            .clicked()
        {
            state.material.desc = state.material.saved.clone();
        }
        let selection = editor.selection().is_some();
        if ui
            .add_enabled_ui(selection && editing, |ui| {
                widgets::button(
                    ui,
                    Some(Icon::Link),
                    "Assign to Selection",
                    ButtonKind::Normal,
                )
            })
            .inner
            .on_hover_text("Use this file for the selected entities' material")
            .clicked()
        {
            for entity in editor.selected() {
                let result = editor.assign_material(entity, &path);
                state.report(result);
            }
        }
    });
    ui.add_space(6.0);

    // The preview: drag to turn the shape and tilt the view.
    let side = ui.available_width().clamp(120.0, 320.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), Sense::click_and_drag());
    ui.painter().rect_filled(rect, 6.0, theme::INSET);
    match state.material.texture {
        Some(texture) => {
            ui.painter().image(
                texture,
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        None => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "No preview without a GPU",
                egui::FontId::proportional(11.5),
                theme::TEXT_TERTIARY,
            );
        }
    }
    if response.dragged()
        && let Some(preview) = &mut state.material.preview
    {
        let delta = response.drag_delta();
        preview.yaw += delta.x * 0.01;
        preview.pitch = (preview.pitch + delta.y * 0.01).clamp(-1.2, 1.2);
    }
    let response = response.on_hover_text("Drag to turn it");
    let _ = response;
    ui.horizontal(|ui| {
        widgets::segmented(
            ui,
            &mut state.material.shape,
            &PreviewShape::ALL.map(|s| (s, s.label())),
        );
    });
    ui.add_space(6.0);

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            crate::inspector::material_fields(ui, &mut state.material.desc, &root);
        });
}
